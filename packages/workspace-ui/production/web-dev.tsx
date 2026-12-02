// Development-only entry; never imported by the production build.
import "./web-dev-hmr";
import { render } from "solid-js/web";
import { capabilities } from "@cortex/workspace-contract";
import { Workspace, createRealPort } from "../src";
import { createDesktopTransport } from "../../../apps/cortex-workspace-desktop/src/transport";

const token = location.hash.slice(1) || sessionStorage.getItem("webdev-token") || "";
if (location.hash) sessionStorage.setItem("webdev-token", token);
history.replaceState(null, "", "/");
async function rpc(operation: string, message: unknown): Promise<any> {
  const response = await fetch("/__webdev/rpc", {
    method: "POST", headers: { "content-type": "application/json", "x-webdev-token": token },
    body: JSON.stringify({operation, message}),
  });
  const reply = await response.json();
  if (!response.ok) throw new Error(reply.error || "Development bridge request failed");
  return reply.result;
}
const native = createDesktopTransport({
  async invoke({ operation, message }) {
    if (operation === "capabilities.get") {
      const projects = await rpc("projects.list", {});
      let operations: string[] = [], ready = false;
      for (const project of projects.filter((p: any) => p.activation !== null)) {
        const status = await rpc("projects.status", {projectId: project.projectId});
        if (status.ready === true) { ready = true; operations = status.capabilities.operations; }
      }
      return {...capabilities("web-dev", "0", operations), attachments: ready};
    }
    return rpc(operation, message);
  },
  async listen(listener) {
    const controller = new AbortController();
    void (async () => {
      try {
        const res = await fetch("/__webdev/events", {headers: {"x-webdev-token": token}, signal: controller.signal});
        if (!res.ok || !res.body) throw new Error("event stream unavailable");
        listener({type: "connection", state: "connected"});
        const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
        let pending = "";
        while (true) {
          const {value, done} = await reader.read();
          if (done) break;
          pending += value;
          let end;
          while ((end = pending.indexOf("\n")) >= 0) {
            const line = pending.slice(0, end); pending = pending.slice(end + 1);
            if (line) listener(JSON.parse(line));
          }
        }
      } catch { /* Report a dropped stream below. */ }
      finally { if (!controller.signal.aborted) listener({type:"connection", state:"disconnected"}); }
    })();
    return () => controller.abort();
  },
});
render(() => <Workspace port={createRealPort({transport: native.transport, actorId:"local-peer", registry:true, localCode:true})} />, document.getElementById("root")!);
