import "./fixture-storage";
import { render } from "solid-js/web";
import { emptySession, emptyWorkspace, LOCAL_MACHINE_ID, type Worker } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import "../src/mockup-styles.css";
import "../src/workspace.css";
import { projection, scriptedPort, withTask } from "./support";

// Disposable fake data for capturing the responsive workers list. `?open` opens the sheet, `?expand` also opens the first
// "Full brief". No service, engines or real stores; storage stays in memory.
const q = new URLSearchParams(location.search);
const BRIEF = (n: number) => `Owner request ${n}: the 'seen/read' status of tasks must be stored in the service database so the computer and the phone always show the same read status. Today it lives only in each client's localStorage (key \`cw.seen-sidebar-changes\`, packages/workspace-ui/src/unseen.ts).\n\nImplement server-side persistence: store per-task seen markers in the workspace service's database, expose read/mark-seen through the existing workspace protocol, push updates to all connected clients so marking seen on one device updates the other live, and switch the UI to it.\n\nKeep the storage format unchanged and add tests.`;
const worker = (patch: Partial<Worker>): Worker => ({ id: "w", taskId: "t", executionId: "e", role: "general", roleLabel: "Backend developer", status: "working", lane: "execution", goal: BRIEF(1), now: "Editing crates/workspace-service/src/seen.rs", waitsFor: null, scope: [], route: { model: "opus-5.5", effort: "high" }, attempt: null, elapsedMs: 754000, runningSince: null, context: null, usage: null, result: null, activity: [], ...patch });
const state = withTask(emptyWorkspace(), "Sync seen status");
state.machines[0].connection = "connected";
state.tasks[0].status = "working"; state.tasks[0].process = "live";
state.workers = [
  worker({ id: "w" }),
  worker({ id: "w2", roleLabel: "Mobile developer", goal: BRIEF(2), now: null, waitsFor: "Backend developer", status: "pending", route: { model: "gpt-6-luna", effort: "medium" } }),
  worker({ id: "w3", roleLabel: "Frontend / UX developer", goal: BRIEF(3), status: "completed", now: null, result: { summary: "The workers list now opens as a sheet with one clipped line per worker; the full brief stays behind an explicit expand.", checks: [], reportId: "r_x", edits: [] } as Worker["result"], elapsedMs: 301000 }),
  worker({ id: "w4", role: "explorer", roleLabel: "Security investigator", goal: "Audit the new read-state endpoint.", status: "working", now: "Reading protocol.rs", route: { model: "sonnet-5.5", effort: "low" }, elapsedMs: 42000 }),
  worker({ id: "w5", role: "reviewer", roleLabel: "Reviewer", goal: BRIEF(5), status: "completed", now: null, result: { summary: "Approved with two small remarks.", checks: [], reportId: "r_y", edits: [] } as Worker["result"], elapsedMs: 120000 }),
];
state.sessions = [emptySession("t")];
const p = scriptedPort({ capabilities: { everything: true, operations: [] } });
history.replaceState(null, "", `/m/${LOCAL_MACHINE_ID}/t/t/workers/w`);
render(() => <Workspace port={p.port} />, document.getElementById("root")!);
setTimeout(() => p.emit(projection("1", state)), 50);
setTimeout(() => {
  const pop = document.querySelector<HTMLElement>(".ws-worker-pop");
  if (q.has("open") && pop) pop.showPopover();
  if (q.has("expand")) document.querySelector<HTMLDetailsElement>(".ws-worker-pop details.wp-brief")?.setAttribute("open", "");
  document.documentElement.dataset.fixture = "ready";
}, 600);
