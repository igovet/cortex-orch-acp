const fs = require("fs");
const cp = require("child_process");
const readline = require("readline");
const http = require("http");
const crypto = require("crypto");

const [engines] = process.argv.slice(2);
if (!engines) throw new Error("usage: probe-bundled-mcp-e2e.js /absolute/engines");

let root;
let server;
let pwSocketDir;

function rpc(command, args, env, requests) {
  return new Promise((resolve, reject) => {
    const child = cp.spawn(command, args, { cwd: root, env: { ...process.env, ...env }, stdio: ["pipe", "pipe", "pipe"] });
    let stderr = "";
    const replies = [];
    let next = 0;
    let settled = false;
    const timer = setTimeout(() => fail(new Error(`MCP timeout: ${stderr.slice(-1000)}`)), 30000);
    const fail = (error) => { if (!settled) { settled = true; clearTimeout(timer); child.kill("SIGKILL"); reject(error); } };
    const finish = () => { if (!settled) { settled = true; clearTimeout(timer); child.kill("SIGTERM"); setTimeout(() => child.kill("SIGKILL"), 1000).unref(); resolve({ replies, stderr }); } };
    const sendNext = () => {
      if (next >= requests.length) return;
      const request = requests[next++];
      child.stdin.write(`${JSON.stringify(request)}\n`);
      if (request.id === undefined) sendNext();
    };
    child.stderr.on("data", (chunk) => (stderr += chunk));
    readline.createInterface({ input: child.stdout }).on("line", (line) => {
      let reply;
      try { reply = JSON.parse(line); } catch { fail(new Error(`non-JSON MCP stdout: ${line.slice(0, 200)}`)); return; }
      replies.push(reply);
      if (!requests.some((request) => request.id === reply.id)) { fail(new Error(`unexpected MCP response id: ${JSON.stringify(reply.id)}`)); return; }
      if (reply.error || reply.result?.isError === true) { fail(new Error(`MCP error for id ${reply.id}: ${JSON.stringify(reply.error || reply.result)}`)); return; }
      if (reply.id === requests.at(-1).id) finish(); else sendNext();
    });
    child.on("error", fail);
    sendNext();
  });
}

const initialize = (name) => ({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name, version: "1" } } });
const initialized = { jsonrpc: "2.0", method: "notifications/initialized" };
const summarize = (x) => x.replies.map((reply) => ({ id: reply.id, result: reply.result && { serverInfo: reply.result.serverInfo, tools: reply.result.tools?.length, content: reply.result.content?.[0]?.text?.slice(0, 700) } }));

(async () => {
  root = fs.mkdtempSync("/tmp/cortex-mcp-e2e-");
  fs.chmodSync(root, 0o700);
  fs.writeFileSync(`${root}/index.html`, "<!doctype html><h1 id='known'>Cortex MCP E2E Heading</h1>", { mode: 0o600 });
  for (const name of ["long-runtime", "out", "profile"]) fs.mkdirSync(`${root}/${name}`, { mode: 0o700 });
  const cbm = await rpc(`${engines}/mcp/codebase-memory-mcp`, [], { HOME: `${root}/profile`, CBM_ALLOWED_ROOT: root, CBM_RUNTIME_DIR: `${root}/long-runtime`, CBM_CACHE_DIR: `${root}/long-runtime`, XDG_CONFIG_HOME: `${root}/profile`, XDG_DATA_HOME: `${root}/profile` }, [initialize("cbm"), initialized, { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }, { jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "list_projects", arguments: {} } }]);
  const cbmText = cbm.replies.find((reply) => reply.id === 3)?.result?.content?.[0]?.text || "";
  if (!/^projects:\s+0/m.test(cbmText) || !/^total:\s+0/m.test(cbmText)) throw new Error(`unexpected CBM list_projects response: ${cbmText}`);
  console.log("CBM", JSON.stringify(summarize(cbm)));
  server = http.createServer((req, res) => { res.writeHead(200, { "content-type": "text/html" }); res.end(fs.readFileSync(`${root}/index.html`)); });
  await new Promise((resolve, reject) => { server.once("error", reject); server.listen(0, "127.0.0.1", resolve); });
  const url = `http://127.0.0.1:${server.address().port}/`;
  pwSocketDir = fs.mkdtempSync("/tmp/cw-pw-");
  fs.chmodSync(pwSocketDir, 0o700);
  const pw = await rpc(`${engines}/node/bin/node`, [`${engines}/node_modules/@playwright/mcp/cli.js`, "--headless", "--isolated", "--browser", "chromium", "--executable-path", `${engines}/mcp/chromium/chrome-headless-shell`], { HOME: `${root}/profile`, TMPDIR: `${root}/long-runtime`, PLAYWRIGHT_MCP_OUTPUT_DIR: `${root}/out`, PWTEST_SOCKETS_DIR: pwSocketDir, XDG_CACHE_HOME: `${root}/long-runtime`, XDG_CONFIG_HOME: `${root}/profile` }, [initialize("pw"), initialized, { jsonrpc: "2.0", id: 2, method: "tools/list", params: {} }, { jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "browser_navigate", arguments: { url } } }, { jsonrpc: "2.0", id: 4, method: "tools/call", params: { name: "browser_tabs", arguments: { action: "select", index: 0 } } }, { jsonrpc: "2.0", id: 5, method: "tools/call", params: { name: "browser_snapshot", arguments: {} } }, { jsonrpc: "2.0", id: 6, method: "tools/call", params: { name: "browser_take_screenshot", arguments: {} } }]);
  const snapshot = fs.readdirSync(`${root}/out`).find((name) => name.endsWith(".yml"));
  const screenshot = fs.readdirSync(`${root}/out`).find((name) => name.endsWith(".png"));
  if (!snapshot || !fs.readFileSync(`${root}/out/${snapshot}`, "utf8").includes('heading "Cortex MCP E2E Heading"')) throw new Error("rendered heading missing from Playwright snapshot");
  if (!screenshot) throw new Error("Playwright screenshot missing");
  const png = fs.readFileSync(`${root}/out/${screenshot}`);
  if (png.length < 100 || !png.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) throw new Error("invalid Playwright PNG evidence");
  console.log("PW", JSON.stringify(summarize(pw)));
  console.log(`EVIDENCE root=${root} screenshot=${root}/out/${screenshot} sha256=${crypto.createHash("sha256").update(png).digest("hex")}`);
})().catch((error) => { console.error(error); process.exitCode = 1; }).finally(() => {
  if (server) server.close();
  if (pwSocketDir) fs.rmSync(pwSocketDir, { recursive: true, force: true });
  if (root && process.env.KEEP_EVIDENCE !== "1") fs.rmSync(root, { recursive: true, force: true });
});
