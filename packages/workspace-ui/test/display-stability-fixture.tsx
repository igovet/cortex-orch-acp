// Disposable rendered fixture: actual Workspace and RealPort, with no store, engine, or native account.
import { render } from "solid-js/web";
import { emptyWorkspace, LOCAL_MACHINE_ID, routeIdOf, type Worker } from "@cortex/workspace-domain";
import { Workspace, createRealPort } from "../src";
import { capabilitiesWire, scriptedTransport, wireTask } from "./support";

const query = new URLSearchParams(location.search);
const p = "display-fixture";
const task = "display-task";
const recorded = "accepted-task";
const working: Worker = {
  id: "worker", taskId: task, executionId: "execution", role: "general", status: "working",
  lane: "execution", goal: "Keep display stable", activity: [], now: null, waitsFor: null,
  scope: [], route: null, attempt: { n: 1, of: 1 }, elapsedMs: null, runningSince: null,
  context: null, usage: null, result: null,
};
const config = emptyWorkspace().machines[0].config;
const models = [
  ["codex-acp", "astra", "Astra"],
  ["claude-agent-acp", "opus", "Opus"],
] as const;
for (const [engine, id, label] of models) {
  config.catalogue[engine].models = [{ id, routeId: routeIdOf(engine, id), label, efforts: ["high"], observed: true }];
  config.setup[engine].status = "connected";
  config.surfaces.routing.engines[engine].enabled = [id];
}
config.surfaces.user_defaults.coordinator = { engine: "codex-acp", model: "astra", effort: "high", parameters: {} };

let legacy = query.has("legacy"), phase = 1, high = 1, failDetails = false, failBoard = false;
let boardReads = 0, detailReads = 0, factsReads = 0;
let releaseFacts: (() => void) | undefined;
const settings = (opus: boolean) => ({
  model: opus ? routeIdOf("claude-agent-acp", "opus") : routeIdOf("codex-acp", "astra"),
  effort: "high", mode: "guarded", language: "en",
});
function product(board: boolean) {
  return { tasks: {
    [task]: { settings: settings(!(legacy && board) && phase === 1) },
    [recorded]: { status: "done", closedAs: "as_is", title: "Accepted result fixture",
      doneAt: 1_790_000_000_000, acceptance: { version: String(59000 + phase), displayVersion: legacy && board ? 59000 + phase : phase, digest: `result-${phase}` } },
  }, sprints: [], messages: [] };
}
const { transport, send } = scriptedTransport({
  "service.capabilities": () => ({ methods: ["machine.call", "native.query", "native.board"], machine: true }),
  "projects.list": () => [{ projectId: p, displayName: "Display fixture", canonicalRoot: "/disposable", activation: {} }],
  "capabilities.get": () => capabilitiesWire(["capabilities.get", "project.snapshot", "decisions.list", "history.page"]),
  "native.board": () => ({
    protocol: { major: 2, mapping: 2 }, projectId: p, generation: "fixture", version: String(high), highWatermark: String(high),
    data: { type: "board", value: { highWatermark: String(high), nextCursor: null, items: [
      wireTask({ taskId: task, version: String(high), title: "Working fixture",
        executionId: "execution", phase: "execution", runtimeState: "EXECUTING", executionState: "running" }),
      wireTask({ taskId: recorded, title: "Accepted result fixture",
        executionId: "done", phase: "result", runtimeState: "COMPLETED", executionState: "result" }),
    ] } },
  }),
  "decisions.list": () => {
    detailReads++;
    if (failDetails) throw new Error("Disposable conversation read failure");
    return { items: [], nextCursor: null, highWatermark: String(high) };
  },
  "history.page": () => ({ items: [], nextCursor: null, highWatermark: "0" }),
  "machine.call": raw => {
    const { op } = raw as { op: string };
    const ok = (result: unknown) => ({ ok: true, result });
    switch (op) {
      case "product.board":
        boardReads++;
        if (failBoard) return { ok: false, code: "fixture_failure" };
        return ok(product(true));
      case "product.read": {
        factsReads++;
        const value = ok(product(false));
        if (query.has("compact") && !releaseFacts && factsReads === 1) {
          return new Promise(resolve => { releaseFacts = () => resolve(value); });
        }
        return value;
      }
      case "workers": return ok([working]);
      case "repo.snapshot": return ok(null);
      case "project.config.read": return ok({ value: {}, tokens: {} });
      case "config.read": return ok({ config: structuredClone(config), connections: [], tokens: {}, usage: [] });
      default: return ok({});
    }
  },
});
const base = `/m/${LOCAL_MACHINE_ID}`;
const view = query.get("view");
history.replaceState(null, "", view === "workers" ? `${base}/t/${task}/workers/worker`
  : view === "chat" ? `${base}/t/${task}` : `${base}/p/${p}/board`);
Object.assign(window, { displayFixture: {
  update(change: { phase?: number; failBoard?: boolean; failDetails?: boolean; legacy?: boolean } = {}) {
    phase = change.phase ?? phase;
    legacy = change.legacy ?? legacy;
    failBoard = change.failBoard ?? failBoard;
    failDetails = change.failDetails ?? failDetails;
    high++;
    send({ type: "invalidated", projectId: p });
  },
  releaseFacts: () => releaseFacts?.(),
  counts: () => ({ boardReads, detailReads, factsReads }),
} });
render(() => <Workspace port={createRealPort({ transport, actorId: "render-fixture", registry: true, streamFactsMs: 40 })} />,
  document.getElementById("root")!);
