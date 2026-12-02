// From packages/workspace-ui: xvfb-run -a -s '-screen 0 1280x900x24 -nolisten tcp' timeout --kill-after=5 60 node test/markdown-visual.driver.mjs
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { dirname, join, basename } from "node:path";
import { mkdtemp, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { setTimeout as sleep } from "node:timers/promises";
import { createServer } from "vite";

assert.match(process.env.DISPLAY ?? "", /^:[1-9][0-9]+$/, "launch with xvfb-run in a private Xvfb");
const authority = process.env.XAUTHORITY ?? "";
assert.equal(basename(authority), "Xauthority");
assert.match(basename(dirname(authority)), /^xvfb-run\./, "require xvfb-run's disposable Xauthority directory");
assert.equal((await stat(dirname(authority))).mode & 0o077, 0, "Xauthority directory must be private");
const scratch = await mkdtemp(join(process.env.CORTEX_COMMAND_TMPDIR || tmpdir(), "cortex-markdown-"));
const env = { ...process.env, HOME: scratch, XDG_CONFIG_HOME: join(scratch, "config"), XDG_CACHE_HOME: join(scratch, "cache"),
  XDG_DATA_HOME: join(scratch, "data"), XDG_STATE_HOME: join(scratch, "state"), WAYLAND_DISPLAY: "", WAYLAND_SOCKET: "", GDK_BACKEND: "x11" };
let server, browser, closed;
try {
  server = await createServer({ root: process.cwd(), cacheDir: join(scratch, "vite"), server: { host: "127.0.0.1", port: 0 } });
  await server.listen();
  const origin = "http://127.0.0.1:" + server.httpServer.address().port;
  browser = spawn("google-chrome", ["--ozone-platform=x11", "--remote-debugging-pipe", "--no-first-run",
    "--no-default-browser-check", "--no-proxy-server", "--disable-background-networking", "--disable-breakpad",
    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1", "--window-size=1220,860",
    "--force-device-scale-factor=1", "--user-data-dir=" + join(scratch, "chrome"), "about:blank"],
    { env, stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
  closed = new Promise((resolve, reject) => { browser.once("close", resolve); browser.once("error", reject); });
  await exercise(browser, origin);
} finally {
  if (browser && browser.exitCode === null) browser.kill("SIGTERM");
  if (closed) await closed.catch(() => {});
  await server?.close();
  await rm(scratch, { recursive: true, force: true });
}

async function exercise(browser, origin) {
  let seq = 0, pending = "";
  const commands = new Map(), incoming = browser.stdio[4];
  incoming.setEncoding("utf8").on("data", data => {
    pending += data;
    for (let end; (end = pending.indexOf("\0")) >= 0;) {
      const { id, error, result } = JSON.parse(pending.slice(0, end));
      pending = pending.slice(end + 1);
      const waiter = commands.get(id);
      if (!waiter) continue;
      clearTimeout(waiter.timer);
      commands.delete(id);
      if (error) waiter.reject(Error(error.message)); else waiter.resolve(result);
    }
  });
  const call = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
    const id = ++seq;
    const timer = setTimeout(() => { commands.delete(id); reject(Error("Timed out: " + method)); }, 7000);
    commands.set(id, { timer, resolve, reject });
    browser.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + "\0");
  });
  const { targetId } = await call("Target.createTarget", { url: "about:blank", newWindow: true });
  const { sessionId } = await call("Target.attachToTarget", { targetId, flatten: true });
  const page = (method, params) => call(method, params, sessionId);
  const evaluate = async expression => {
    const response = await page("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
    if (response.exceptionDetails) throw Error(response.exceptionDetails.exception?.description ?? response.exceptionDetails.text);
    return response.result.value;
  };
  const wait = async (expression, expected) => {
    for (let i = 0; i < 160; i++) {
      if (await evaluate(expression) === expected) return;
      await sleep(50);
    }
    assert.equal(await evaluate(expression), expected, expression);
  };
  const x = (...args) => execFileSync("xdotool", args, { env });
  const keys = (...args) => x("key", "--clearmodifiers", ...args);
  const type = text => x("type", "--clearmodifiers", "--", text);
  await call("Target.activateTarget", { targetId });
  await call("Browser.grantPermissions", { origin, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"] });
  await page("Page.navigate", { url: origin + "/test/markdown-visual.html" });
  await wait("!!window.fixture && !!document.querySelector('.dock textarea[aria-label=Message]')", true);
  await evaluate("document.fonts.ready.then(() => null)");
  await evaluate("window.field = document.querySelector('.dock textarea[aria-label=Message]'); field.focus()");
  await wait("document.activeElement === field && field.parentElement.hasAttribute('data-editing')", true);

  const tick = String.fromCharCode(96);
  const fence = tick.repeat(3);
  const typed = "---\n\n" + fence + "\nconst answer = 42;\n" + fence;
  const pasted = [
    "/skill-management 3/4.5 [docs](https://example.invalid/docs) and ./guide.md", "", "    ", "---", "",
    fence + "ts", "  const x = 1;   ", "---", fence, "", "After",
  ].join("\n");
  const fieldValue = value => wait("field.value", value);
  const count = (selector, scope = "field.parentElement") => evaluate(scope + ".querySelectorAll(" + JSON.stringify(selector) + ").length");
  const sent = async (index, text, block) => {
    await evaluate("field.closest('.mc').querySelector('[aria-label=\"Send message now\"]').click()");
    await wait("fixture.sent[" + index + "]", text);
    await fieldValue("");
    await wait("[...document.querySelectorAll('.mine')].at(-1)?.querySelector('pre code')?.textContent", block);
    assert.equal(await count("hr", "[...document.querySelectorAll('.mine')].at(-1)"), 1);
  };

  // Take an actual screenshot of the editor and sample its rule, fence and ordinary blank line
  // well away from text and caret. Pixel tests catch a hidden or covered decoration.
  const snapshot = async () => {
    const metrics = await evaluate("(" + (() => {
      const field = document.activeElement;
      const b = field.getBoundingClientRect();
      const r = field.parentElement.querySelector(".md-hr").getBoundingClientRect();
      const c = field.parentElement.querySelector(".md-fence").getBoundingClientRect();
      const plain = [...field.parentElement.querySelectorAll(".md-l")]
        .find(node => !node.textContent && !node.classList.contains("md-code"));
      const n = plain.getBoundingClientRect();
      return { x: Math.floor(b.left), y: Math.floor(b.top), width: Math.floor(b.width), height: Math.floor(b.height),
        ruleY: Math.floor((r.top + r.bottom) / 2 - Math.floor(b.top)),
        codeY: Math.floor((c.top + c.bottom) / 2 - Math.floor(b.top)),
        plainY: Math.floor((n.top + n.bottom) / 2 - Math.floor(b.top)) };
    }).toString() + ")()");
    const { x, y, width, height, ruleY, codeY, plainY } = metrics;
    const { data } = await page("Page.captureScreenshot", { clip: { x, y, width, height, scale: 1 } });
    const pixels = await evaluate("(" + (async (data, col, rule, code, plain) => {
      const img = new Image();
      img.src = "data:image/png;base64," + data;
      await img.decode();
      const canvas = document.createElement("canvas");
      canvas.width = img.width;
      canvas.height = img.height;
      const ctx = canvas.getContext("2d");
      ctx.drawImage(img, 0, 0);
      const rgb = y => [...ctx.getImageData(col, y, 1, 1).data].slice(0, 3).join(",");
      return { rule: [rule - 1, rule, rule + 1].map(rgb), code: rgb(code), plain: rgb(plain) };
    }).toString() + ")(" + JSON.stringify(data) + "," + [Math.floor(width * 0.8), ruleY, codeY, plainY].join(",") + ")");
    return { ...pixels, sha256: createHash("sha256").update(Buffer.from(data, "base64")).digest("hex") };
  };

  keys("minus", "minus", "minus", "shift+Return", "shift+Return", "grave", "grave", "grave");
  const paired = "---\n\n" + fence + "\n\n" + fence;
  await fieldValue(paired);
  assert.deepEqual(await evaluate("[field.selectionStart, field.selectionEnd]"), [9, 9]);
  keys("ctrl+z");
  assert.notEqual(await evaluate("field.value"), paired);
  keys("ctrl+shift+z");
  await fieldValue(paired);
  await evaluate("field.setSelectionRange(9, 9)");
  type("const answer = 42;");
  await fieldValue(typed);
  const typedPaint = await snapshot();
  await sent(0, typed, "const answer = 42;");

  await page("Emulation.setDeviceMetricsOverride", { width: 390, height: 800, deviceScaleFactor: 1, mobile: false });
  await wait("window.innerWidth", 390);
  const paste = async text => {
    await evaluate("field.focus(); navigator.clipboard.writeText(" + JSON.stringify(text) + ")");
    keys("ctrl+v");
    await fieldValue(text);
  };
  await paste(pasted);
  assert.equal(await count(".md-hr"), 1, "separator inside the fence stays code");
  assert.equal(await count(".md-slash-skill"), 1);
  assert.equal(await evaluate("getComputedStyle(field.parentElement.querySelector('.md-slash-skill')).visibility"), "visible");
  const pastedPaint = await snapshot();
  keys("ctrl+Home", ...Array(8).fill("Right"), ...Array(6).fill("shift+Left"));
  assert.deepEqual(await evaluate("[field.selectionStart, field.selectionEnd, field.selectionDirection]"), [2, 8, "backward"]);
  keys("x");
  await fieldValue(pasted.slice(0, 2) + "x" + pasted.slice(8));
  keys("ctrl+z");
  await fieldValue(pasted);
  keys("ctrl+End");
  await page("Input.imeSetComposition", { text: "中", selectionStart: 1, selectionEnd: 1 });
  await wait("field.parentElement.hasAttribute('data-composing')", true);
  assert.equal(await evaluate("getComputedStyle(field.parentElement.querySelector('.md-fence')).visibility"), "hidden");
  assert.equal(await evaluate("getComputedStyle(field.parentElement.querySelector('.md-slash-skill')).visibility"), "hidden");
  assert.equal(await evaluate("fixture.sent.length"), 1);
  await page("Input.insertText", { text: "中" });
  await fieldValue(pasted + "中");
  await wait("field.parentElement.hasAttribute('data-composing')", false);
  await sent(1, pasted + "中", "  const x = 1;   \n---");
  assert.deepEqual(await evaluate("[...[...document.querySelectorAll('.mine')].at(-1).querySelectorAll('a')].map(a => a.textContent)"), ["docs", "./guide.md"]);
  const sentFrame = await page("Page.captureScreenshot", { format: "png" });
  await paste("> " + fence + "\n> inner\n> " + fence);
  assert.equal(await count(".md-box-quote.md-code"), 3, "quoted Markdown keeps the fence classification");
  assert.notEqual(await evaluate("getComputedStyle(field.parentElement.querySelector('.md-box-quote.md-code')).backgroundColor"), "rgba(0, 0, 0, 0)");
  console.log(JSON.stringify({ typedPaint, pastedPaint, sentFrameSha256: createHash("sha256").update(Buffer.from(sentFrame.data, "base64")).digest("hex") }));
  for (const [kind, paint] of [["typed", typedPaint], ["pasted", pastedPaint]]) {
    assert.ok(paint.rule.some(pixel => pixel !== paint.plain), kind + " Markdown rule paints while editing");
    assert.notEqual(paint.code, paint.plain, kind + " fenced code paints while editing");
  }
}
