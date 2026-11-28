// Opt-in fake-data render of the responsive workers list in host Chrome: static production bundle, headless screenshots.
// Usage: node worker-picker-shots.mjs  -> .workspace-build/worker-picker-ui/shots/*.png
import { build } from "vite";
import { createServer } from "node:http";
import { spawn } from "node:child_process";
import { readFile, mkdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
const root = fileURLToPath(new URL("../../../", import.meta.url));
const out = root + ".workspace-build/worker-picker-ui";
await mkdir(out + "/shots", { recursive: true });
await build({ configFile: root + "packages/workspace-ui/vite.config.ts", root: root + "packages/workspace-ui", logLevel: "error", build: { outDir: out + "/bundle", emptyOutDir: true, rollupOptions: { input: root + "packages/workspace-ui/test/worker-picker.html" } } });
const server = createServer(async (req, res) => {
  try {
    const path = new URL(req.url, "http://localhost").pathname;
    if (path.includes("..")) throw Error("Invalid path");
    const body = await readFile(out + "/bundle" + (path === "/" ? "/test/worker-picker.html" : path));
    res.setHeader("Content-Type", path.endsWith(".js") ? "text/javascript" : path.endsWith(".css") ? "text/css" : "text/html");
    res.end(body);
  } catch { res.writeHead(404); res.end(); }
});
await new Promise(r => server.listen(0, "127.0.0.1", r));
const base = "http://127.0.0.1:" + server.address().port + "/";
const shots = [["phone-closed", "390,844", ""], ["phone-open", "390,844", "?open"], ["phone-expanded", "390,844", "?open&expand"], ["desktop-open", "1280,800", "?open"], ["desktop-closed", "1280,800", ""]];
let code = 0;
try {
  for (const [name, size, query] of shots) {
    const status = await new Promise(resolve => { const c = spawn("timeout", ["--kill-after=5", "60", "google-chrome", "--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=2", `--window-size=${size}`, "--virtual-time-budget=5000", `--screenshot=${out}/shots/${name}.png`, base + query], { stdio: "inherit" }); c.on("exit", s => resolve(s ?? 1)); });
    if (status !== 0) code = status;
  }
} finally { server.close(); }
process.exitCode = code;
