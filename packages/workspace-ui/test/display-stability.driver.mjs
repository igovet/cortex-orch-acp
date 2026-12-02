// Run in a private authenticated Xvfb using the command in the display handoff.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { createServer } from "vite";

const legacy = process.argv.includes("--legacy");
assert.match(process.env.DISPLAY ?? "", /^:[0-9]+$/, "launch with xvfb-run on a private X display");
assert.ok(process.env.XAUTHORITY, "the private X display requires an authority file");
const scratch = await mkdtemp(join(tmpdir(), "cortex-display-render-"));
const privateDisplay = { ...process.env, GDK_BACKEND: "x11", WAYLAND_DISPLAY: "", WAYLAND_SOCKET: "" };
let server, browser, browserExited;
try {
  server = await createServer({
    root: process.cwd(),
    server: { host: "127.0.0.1", port: 0 },
    plugins: [{
      name: "disposable-display-fixture",
      configureServer(serve) {
        serve.middlewares.use("/display-probe", (_request, response) => {
          response.setHeader("Content-Type", "text/html");
          response.end('<!doctype html><meta charset="utf-8"><div id="root"></div><script type="module" src="/test/display-stability-fixture.tsx"></script>');
        });
      }
    }],
  });
  await server.listen();
  const { port } = server.httpServer.address();
  if (process.argv.includes("--webkit")) {
    browser = spawn("dbus-run-session", ["--", "gjs", "test/display-spinner.webkit.gjs",
      `http://127.0.0.1:${port}/display-probe?view=workers`], {
      env: { ...privateDisplay, HOME: scratch, GIO_USE_VFS: "local", NO_AT_BRIDGE: "1",
        XDG_CONFIG_HOME: join(scratch, "config"), XDG_CACHE_HOME: join(scratch, "cache"),
        XDG_DATA_HOME: join(scratch, "data"), XDG_STATE_HOME: join(scratch, "state") },
      stdio: ["ignore", "inherit", "inherit"],
    });
    browserExited = new Promise((resolve, reject) => {
      browser.once("exit", resolve);
      browser.once("error", reject);
    });
    assert.equal(await browserExited, 0, "WebKit comparison");
  } else {
    await chromium(port);
  }
} finally {
  if (browser && browser.exitCode === null) browser.kill("SIGTERM");
  if (browserExited) await Promise.race([browserExited.catch(() => {}), sleep(4000)]);
  await server?.close();
  await rm(scratch, { recursive: true, force: true });
}

async function chromium(port) {
  browser = spawn("google-chrome", [
    "--ozone-platform=x11", "--remote-debugging-pipe", "--no-first-run", "--no-default-browser-check",
    "--disable-background-networking", "--disable-breakpad", "--no-proxy-server",
    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1", "--window-size=1280,920", "--force-device-scale-factor=1",
    `--user-data-dir=${join(scratch, "chrome")}`, "about:blank",
  ], { env: { ...privateDisplay, HOME: scratch, XDG_CONFIG_HOME: join(scratch, "config"), XDG_CACHE_HOME: join(scratch, "cache") },
    stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"] });
  browserExited = new Promise((resolve, reject) => {
    browser.once("exit", resolve);
    browser.once("error", reject);
  });
  const commands = new Map(), incoming = browser.stdio[4];
  let pending = "", next = 0;
  incoming.setEncoding("utf8");
  incoming.on("data", data => {
    pending += data;
    let end;
    while ((end = pending.indexOf("\0")) >= 0) {
      const entry = JSON.parse(pending.slice(0, end)); pending = pending.slice(end + 1);
      const reply = commands.get(entry.id);
      if (reply) {
        commands.delete(entry.id);
        clearTimeout(reply.deadline);
        if (entry.error) reply.reject(Error(entry.error.message));
        else reply.resolve(entry.result);
      }
    }
  });
  function cmd(method, params = {}, sessionId) {
    return new Promise((resolve, reject) => {
      const id = ++next;
      const deadline = setTimeout(() => { commands.delete(id); reject(Error(`No browser reply: ${method}`)); }, 8000);
      commands.set(id, { resolve, reject, deadline });
      browser.stdio[3].write(JSON.stringify({ id, method, params, sessionId }) + "\0");
    });
  }
  async function newWindow() {
    const { targetId } = await cmd("Target.createTarget", { url: "about:blank", newWindow: true });
    const { sessionId } = await cmd("Target.attachToTarget", { targetId, flatten: true });
    return { targetId, sessionId, ...await cmd("Browser.getWindowForTarget", { targetId }) };
  }
  async function evaluate(window, expression) {
    const reply = await cmd("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }, window.sessionId);
    if (reply.exceptionDetails) throw Error(reply.exceptionDetails.exception?.description ?? reply.exceptionDetails.text);
    return reply.result.value;
  }
  async function go(window, view, compact = false) {
    await cmd("Target.activateTarget", { targetId: window.targetId });
    await cmd("Page.navigate", { url: `http://127.0.0.1:${port}/display-probe?view=${view}${legacy ? "&legacy" : ""}${compact ? "&compact" : ""}` }, window.sessionId);
    await until(window, "Boolean(window.displayFixture)", true);
  }
  async function until(window, expression, expected) {
    let value;
    for (let attempt = 0; attempt < 160; attempt++) {
      try { value = await evaluate(window, expression); } catch { value = undefined; }
      if (value === expected) return;
      await sleep(50);
    }
    const glimpse = await evaluate(window, "document.body?.innerText?.slice(-1800)");
    throw Error(`Expected ${JSON.stringify(expected)}, got ${JSON.stringify(value)} for ${expression}: ${glimpse}`);
  }
  const update = (window, change) => evaluate(window, `window.displayFixture.update(${JSON.stringify(change)})`);
  async function sampled(window, expression, times = 7) {
    const values = [];
    for (let i = 0; i < times; i++) { values.push(await evaluate(window, expression)); await sleep(45); }
    return values;
  }
  const label = `document.body.innerText.match(/Closed as is, accepted v\\d+/)?.[0]`;
  const route = `document.querySelector('[aria-label^="Coordinator model:"]')?.getAttribute("aria-label")`;
  const accepted = n => `Closed as is, accepted v${n}`;
  function only(samples, value) { assert.deepEqual([...new Set(samples)], [value]); }
  const log = { legacy };
  const windows = [await newWindow(), await newWindow()];
  assert.notEqual(windows[0].windowId, windows[1].windowId, "two distinct displayed windows");
  const sawFacts = "window.displayFixture?.counts().factsReads > 0";
  const release = window => evaluate(window, "window.displayFixture.releaseFacts()");
  await go(windows[0], "board", true);
  await go(windows[1], "board", true);
  await until(windows[0], label, accepted(legacy ? 59001 : 1));
  await until(windows[1], sawFacts, true);
  await release(windows[1]);
  await until(windows[1], label, accepted(1));
  log.boardsBefore = await Promise.all(windows.map(window => sampled(window, label, 4)));
  only(log.boardsBefore[0], accepted(legacy ? 59001 : 1));
  only(log.boardsBefore[1], accepted(1));
  await until(windows[0], sawFacts, true);
  if (!legacy) {
    // Let a newer board land before releasing the full reply that sampled v1.
    await update(windows[0], { phase: 2, failDetails: true });
    await until(windows[0], label, accepted(2));
    await release(windows[0]);
    only(await sampled(windows[0], label), accepted(2));
    const details = "window.displayFixture.counts().detailReads";
    for (let attempt = 0; attempt < 3; attempt++) {
      const before = await evaluate(windows[0], details);
      await update(windows[0], { failDetails: true });
      await until(windows[0], `${details} > ${before}`, true);
    }
    const error = 'document.body.innerText.includes("Task conversation details could not be read.")';
    await until(windows[0], error, true);
    only(await sampled(windows[0], label), accepted(2));
    await update(windows[0], { failDetails: false });
    await until(windows[0], error, false);
    await update(windows[1], { phase: 2 });
    await until(windows[1], label, accepted(2));
    log.boardsAfter = await Promise.all(windows.map(window => sampled(window, label, 4)));
    for (const labels of log.boardsAfter) only(labels, accepted(2));
  } else {
    await release(windows[0]);
    await until(windows[0], label, accepted(1));
  }

  await go(windows[1], "chat", true);
  await until(windows[1], route, `Coordinator model: ${legacy ? "Astra" : "Opus"}`);
  log.routeBefore = await sampled(windows[1], route, 4);
  only(log.routeBefore, `Coordinator model: ${legacy ? "Astra" : "Opus"}`);
  await until(windows[1], sawFacts, true);
  await release(windows[1]);
  await until(windows[1], route, "Coordinator model: Opus");
  log.route = await sampled(windows[1], route);
  only(log.route, "Coordinator model: Opus");

  await update(windows[1], { failBoard: true, failDetails: true });
  await sleep(200);
  only(await sampled(windows[1], route, 4), "Coordinator model: Opus");
  await update(windows[1], { phase: 2, failBoard: false, failDetails: false });
  await until(windows[1], route, "Coordinator model: Astra");
  only(await sampled(windows[1], route, 4), "Coordinator model: Astra");

  if (!legacy) {
    await update(windows[0], { failBoard: true, failDetails: true });
    only(await sampled(windows[0], label), accepted(2));
    await update(windows[0], { failBoard: false, failDetails: false });
    await until(windows[0], label, accepted(2));
    only(await sampled(windows[0], label), accepted(2));
    log.boardRecovery = accepted(2);
  }

  await go(windows[1], "workers");
  const selector = ".d-title .i-loader.spin";
  await until(windows[1], `Boolean(document.querySelector(${JSON.stringify(selector)}))`, true);
  const spinner = await evaluate(windows[1], `(() => {
    const icon = document.querySelector(${JSON.stringify(selector)});
    const style = getComputedStyle(icon), rect = icon.getBoundingClientRect();
    const cx = rect.x + rect.width / 2, cy = rect.y + rect.height / 2;
    return { tag: icon.localName, animation: style.animationName, willChange: style.willChange, mask: style.maskImage,
      size: [icon.clientWidth, icon.clientHeight], clip: { x: Math.floor(cx) - 10, y: Math.floor(cy) - 10, width: 20, height: 20, scale: 1 } };
  })()`);
  const frames = [];
  for (let time = 0; time < 2400; time += 200) {
    await evaluate(windows[1], `(async () => {
      const animation = document.querySelector(${JSON.stringify(selector)}).getAnimations()[0];
      animation.pause(); await animation.ready; animation.currentTime = ${time + 10};
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    })()`);
    const { data } = await cmd("Page.captureScreenshot", { format: "png", clip: spinner.clip, captureBeyondViewport: false }, windows[1].sessionId);
    frames.push({ data, hash: createHash("sha256").update(Buffer.from(data, "base64")).digest("hex") });
  }
  log.spinner = { ...spinner, frames: frames.map(f => f.hash), distinct: new Set(frames.map(f => f.hash)).size };
  assert.ok(log.spinner.distinct >= 9, "the rendered arc must move through the rotation");
  log.spinner.outsideChanged = await evaluate(windows[1], `(async () => {
    const canvas = new OffscreenCanvas(20, 20), ctx = canvas.getContext("2d");
    const bytes = await Promise.all(${JSON.stringify(frames.map(f => f.data))}.map(async data => {
      const image = await createImageBitmap(await (await fetch("data:image/png;base64," + data)).blob());
      ctx.drawImage(image, 0, 0); return ctx.getImageData(0, 0, 20, 20).data;
    }));
    let changed = 0;
    for (let y = 0; y < 20; y++) for (let x = 0; x < 20; x++) {
      if (x >= 4 && x <= 16 && y >= 4 && y <= 16) continue;
      const at = (y * 20 + x) * 4;
      if (bytes.some(b => b[at] !== bytes[0][at] || b[at + 1] !== bytes[0][at + 1] || b[at + 2] !== bytes[0][at + 2])) changed++;
    }
    return changed;
  })()`);
  await cmd("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] }, windows[1].sessionId);
  log.spinner.reducedMotion = await evaluate(windows[1], `getComputedStyle(document.querySelector(${JSON.stringify(selector)})).animationName`);
  assert.equal(log.spinner.reducedMotion, "ws-pulse");
  console.log(JSON.stringify(log));
  if (!legacy) {
    assert.equal(spinner.tag, "svg");
    assert.equal(spinner.animation, "ws-loader-turn");
    assert.equal(spinner.willChange, "auto");
    assert.equal(spinner.mask, "none");
    assert.deepEqual(spinner.size, [12, 12]);
    assert.equal(log.spinner.outsideChanged, 0);
  }
  await cmd("Browser.close").catch(() => {});
}
