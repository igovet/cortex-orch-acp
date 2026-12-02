// Private test-only Vite-to-UDS adapter. Never shipped as a product transport.
import { createConnection } from "node:net";
import { randomBytes, timingSafeEqual } from "node:crypto";
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const root = process.cwd(), scratch = process.env.WEBDEV_SCRATCH;
if (!scratch || !process.env.WEBDEV_SOCKET) throw new Error("private run required");
const require = createRequire(resolve(root, "packages/workspace-ui/package.json"));
const { createServer } = await import(require.resolve("vite"));
const token = randomBytes(32).toString("hex");
const direct = new Set(["service.status","service.capabilities","projects.list","projects.register","projects.activate","projects.status","projects.rename","projects.remove","native.query","native.board","machine.call","sidebar.read","sidebar.markSeen","directories.search","directories.cancel"]);
const machineReads = new Set(["overview","workflow.describe","config.read","project.config.read","repo.snapshot","repo.file","repo.list","repo.skills","workers","product.read","product.board","product.facts"]);
const workspaceReads = new Set(["project.snapshot","tasks.list","tasks.get","executions.get","decisions.list","decisions.get","results.get","reports.read","history.page","events.page","requests.get","tasks.create"]);
function allowed(op, message) {
  if (op === "machine.call") return machineReads.has(message?.op) || (message?.op === "product.task" && message?.params?.action === "edit") || (message?.op === "product.attachment" && ["upload","read"].includes(message?.params?.action)) || (message?.op === "project.paste_file" && ["stage","save","cancel"].includes(message?.params?.action));
  if (direct.has(op)) return true;
  if (op === "tasks.create" && !(typeof message?.payload?.draftTitle === "string" && message.payload.draftTitle.trim())) return false;
  return workspaceReads.has(message?.operation) && op === message.operation;
}
function frame(value) {
  const b = Buffer.from(JSON.stringify(value));
  if (!b.length || b.length > 8 * 1024 * 1024) throw Error("frame limit");
  const h = Buffer.alloc(4); h.writeUInt32BE(b.length);
  return Buffer.concat([h,b]);
}
function connect(method, params, onMessage, onError) {
  const socket = createConnection(process.env.WEBDEV_SOCKET);
  let data = Buffer.alloc(0);
  socket.on("connect", () => socket.write(frame({jsonrpc:"2.0",id:"webdev",method,params})));
  socket.on("error", onError);
  socket.on("data", chunk => {
    data = Buffer.concat([data,chunk]);
    while (data.length >= 4) {
      const n = data.readUInt32BE(0);
      if (!n || n > 8 * 1024 * 1024) { socket.destroy(); onError(Error("invalid frame")); return; }
      if (data.length < n+4) break;
      try { onMessage(JSON.parse(data.subarray(4,n+4).toString()), socket); }
      catch { socket.destroy(); onError(Error("invalid response")); return; }
      data = data.subarray(n+4);
    }
  });
  return socket;
}
function rpc(method, params) {
  return new Promise((resolve, reject) => {
    let settled = false;
    const finish = (err, value) => { if (settled) return; settled=true; clearTimeout(timer); socket.destroy(); err ? reject(err) : resolve(value); };
    const socket = connect(method, params, reply => {
      if (reply.id !== "webdev" || reply.jsonrpc !== "2.0") return finish(Error("invalid response"));
      finish(reply.error ? Error(reply.error.message) : null, reply.result);
    }, e => finish(e));
    const timer = setTimeout(() => finish(Error("service timeout")), 30000);
  });
}
let origin;
const plugin = {name:"private-webdev-bridge", configureServer(server) {
  server.middlewares.use((req, _res, next) => {
    if (req.url === "/" && req.headers.accept?.includes("text/html")) req.url = "/web-dev.html";
    next();
  });
  // Existing no-engine UI fixture: no private bridge access or real worker delivery.
  server.middlewares.use("/__webdev-worker", (_req,res) => {
    res.writeHead(200,{"content-type":"text/html; charset=utf-8","cache-control":"no-store"});
    res.end('<!doctype html><meta charset="utf-8"><div id="root"></div><script type="module" src="/@fs'+resolve(root,"packages/workspace-ui/test/display-stability-fixture.tsx")+'"></script>');
  });
  server.middlewares.use("/__webdev", async (req,res) => {
    const supplied = Buffer.from(req.headers["x-webdev-token"] || "");
    const expected = Buffer.from(token);
    if (req.headers.host !== new URL(origin).host || (req.headers.origin && req.headers.origin !== origin) ||
        supplied.length !== expected.length || !timingSafeEqual(supplied,expected)) {
      res.writeHead(403); res.end(); return;
    }
    res.setHeader("cache-control","no-store");
    if (req.url === "/events" && req.method === "GET") {
      let acknowledged = false;
      const socket = connect("service.subscribe", {}, message => {
        if (!acknowledged) {
          if (message.id !== "webdev" || !message.result?.subscribed) {res.end(); socket.destroy(); return;}
          acknowledged = true;
          res.writeHead(200, {"content-type":"application/x-ndjson", "x-content-type-options":"nosniff"});
          res.flushHeaders();
        } else if (message.method === "service.event") res.write(JSON.stringify(message.params)+"\n");
      }, () => res.end());
      res.on("close", () => socket.destroy());
      return;
    }
    if (req.url !== "/rpc" || req.method !== "POST") { res.writeHead(404); res.end(); return; }
    try {
      let chunks = [], bytes = 0;
      for await (const chunk of req) { bytes += chunk.length; if (bytes > 8*1024*1024) throw Error("request too large"); chunks.push(chunk); }
      const {operation,message} = JSON.parse(Buffer.concat(chunks).toString());
      if (!allowed(operation,message)) throw Error("web_dev_operation_refused");
      const method = direct.has(operation) ? operation : "workspace";
      const result = await rpc(method,message);
      res.writeHead(200,{"content-type":"application/json"}); res.end(JSON.stringify({result}));
    } catch (e) { res.writeHead(400,{"content-type":"application/json"}); res.end(JSON.stringify({error:String(e.message || "request failed")})); }
  });
}};
const project = await rpc("projects.register", {root:resolve(scratch,"projects/example"), displayName:"Web development"});
await rpc("projects.activate", {projectId:project.projectId});
const server = await createServer({configFile:resolve(root,"packages/workspace-ui/vite.config.ts"), plugins:[plugin], server:{host:"127.0.0.1", port:0, strictPort:false}});
await server.listen();
const address = server.httpServer.address();
origin = "http://127.0.0.1:" + address.port;
writeFileSync(resolve(scratch,"url"), origin + "/web-dev.html#" + token, {mode:0o600});
console.log("Web development server ready; URL is in the private run directory.");
const stop = async () => { await server.close(); process.exit(0); };
process.on("SIGTERM",stop); process.on("SIGINT",stop);
