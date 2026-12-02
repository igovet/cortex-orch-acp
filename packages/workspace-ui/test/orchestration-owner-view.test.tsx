import { existsSync, readFileSync } from "node:fs";
import { render } from "solid-js/web";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { emptySession, emptyWorkspace, mapProjectSlice, type AutomaticContinuation, type AutomaticQueue, type PortCapabilities, type QueryResults, type Worker, type WorkspaceState } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { attemptsSpentOn, buildIndex, refusalLine, refusalReason, reviewDeadEnd, sideWord, stopReason } from "../src/selectors";
import { attemptsByNode, sessionModel, stateChip, workerState } from "../src/session-model";
import { GENERIC_STATUS, inTask, plainReason } from "../src/status-text";
import { createRealPort } from "../src/port/real";
import { capabilitiesWire, flush, projection, scriptedPort, scriptedTransport, wireDecision, wireTask, withTask } from "./support";

// What the owner reads while orchestration misbehaves, from the 2026-11-20 audit of real stores: a replan waiting for a
// cancelled worker, refused worker results, a review that cannot be completed, unknown reason codes, failed attempts and the
// header's way to the pinned decision.
let dispose: (() => void) | undefined;
beforeEach(() => { localStorage.clear(); sessionStorage.clear(); });
afterEach(() => { dispose?.(); document.body.innerHTML = ""; });
const settle = async () => { for (let i = 0; i < 8; i++) await flush(); };

const worker = (patch: Partial<Worker> = {}): Worker => ({ id: "w", taskId: "t", executionId: "e", role: "qa-engineer", status: "completed", lane: "execution", goal: "Check it",
  now: null, waitsFor: null, scope: [], route: null, attempt: null, elapsedMs: null, runningSince: null, context: null, usage: null, activity: [], result: null, ...patch });
const sprint = (automaticQueue?: AutomaticQueue) => ({ id: "sp", projectId: "p", title: "Release", description: "Release", runMode: "automatic", targetBranch: null, planning: "created",
  conversation: [], plan: null, materializedVersion: 1, taskIds: ["t"], queueState: automaticQueue ? "paused" : "running", pauseReason: null, ...(automaticQueue ? { automaticQueue } : {}) }) as never;
type Wire = Parameters<typeof wireTask>[0];
function world(wire: Wire, options: { automatic?: boolean; workers?: Worker[]; hold?: AutomaticQueue; decision?: boolean } = {}): WorkspaceState {
  const s = withTask(emptyWorkspace(), "Release fix");
  s.machines[0].connection = "connected";
  const slice = mapProjectSlice(s.projects[0], [wireTask({ taskId: "t", description: "Release fix", title: "Release fix", titleAvailability: "generated", executionId: "e", ...wire })],
    options.decision ? [wireDecision({ executionId: "e", prompt: "Which branch?" })] : []);
  const out: WorkspaceState = { ...s, tasks: slice.tasks, sessions: slice.sessions, workers: options.workers ?? [] };
  if (options.automatic || options.hold) {
    out.sprints = [sprint(options.hold)];
    out.tasks = out.tasks.map(t => ({ ...t, sprintId: "sp" }));
  }
  return out;
}
const view = (s: WorkspaceState) => buildIndex(s, 0).views[0];
const model = (s: WorkspaceState) => sessionModel(buildIndex(s, 0), "t")!;
async function mount(state: WorkspaceState, path = "/m/local/t/t") {
  const capabilities: PortCapabilities = { everything: true, operations: [] };
  const p = scriptedPort({ capabilities });
  p.port.query = async operation => {
    if (operation === "project.snapshot") return [projection("1", state)] as never;
    return ({ "capabilities.get": capabilities, "project.facts": [], "machine.facts": [] } as Partial<QueryResults>)[operation] as never;
  };
  history.replaceState(null, "", path);
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={p.port} />, root);
  await settle();
  return p;
}
const button = (scope: ParentNode, text: string) => [...scope.querySelectorAll<HTMLElement>("button, a")].find(b => b.textContent?.trim() === text);

const replan: Wire = { phase: "recovery", runtimeState: "RECOVERING", executionState: "recovering", waitReason: "cancelled_worker_stopping:qa-engineer",
  warnings: ["process_exit_pending", "cancelled_worker_stopping"] };

it.each([1440, 390])("keeps mixed wait details in Work details and the actionable question in conversation at %i px", async width => {
  const previous = window.innerWidth;
  Object.defineProperty(window, "innerWidth", { configurable: true, value: width });
  try {
    const pending: Wire = { phase: "waiting", runtimeState: "WAITING_USER", executionState: "waiting_user", orchestrationWaits: [
      { node: "auto", revision: "3", assignmentRef: null, reason: "handoff", nextActor: "runtime", resumeWhen: "coordinator_handoff" },
      { node: "dependent", revision: "3", assignmentRef: null, reason: "dependency:auto", nextActor: "task", resumeWhen: "dependency_completed" },
      { node: "question", revision: "3", assignmentRef: "w", reason: "access_wait", nextActor: "owner", resumeWhen: "owner_action" },
    ] };
    const state = world(pending, { decision: true });
    await mount(state);
    expect(document.querySelector(".ws-wait-list")).toBeNull();
    expect(document.body.textContent).not.toContain("Waiting branches");
    expect(document.body.textContent).toContain("Which branch?");
    dispose?.(); document.body.innerHTML = "";
    await mount(state, "/m/local/t/t/workers");
    const rows = [...document.querySelectorAll(".ws-wait-list > li")];
    expect(rows.map(row => row.querySelector("span")?.textContent)).toEqual(["auto", "dependent", "question"]);
    expect(rows[0].textContent).toContain("Next: system");
    expect(rows[1].textContent).toContain("Next: holding task");
    expect(rows[2].textContent).toContain("Next: you");
  } finally { Object.defineProperty(window, "innerWidth", { configurable: true, value: previous }); }
});

it("shows named dependency and coordinator waits, omits an independent node, and clears settled waits", async () => {
  const pending: Wire = {
    phase: "execution", runtimeState: "EXECUTING", executionState: "running",
    orchestrationWaits: [
      { node: "a", revision: "3", assignmentRef: "asg-a", reason: "handoff", nextActor: "runtime", resumeWhen: "coordinator_handoff" },
      { node: "b", revision: "3", assignmentRef: null, reason: "dependency:a", nextActor: "task", resumeWhen: "dependency_completed" },
    ],
  };
  const p = await mount(world(pending), "/m/local/t/t/workers");
  const rows = [...document.querySelectorAll(".ws-wait-list > li")];
  expect(rows.map(row => row.querySelector("span")?.textContent)).toEqual(["a", "b"]);
  expect(rows[0].textContent).toContain("a: handoff · Next: system · resumes when coordinator handoff");
  expect(rows[0].textContent).toContain("Plan revision 3 · Assignment asg-a");
  expect(rows[1].textContent).toContain("b: dependency:a · Next: holding task · resumes when dependency completed");
  p.emit(projection("2", world({ ...pending, orchestrationWaits: [] })));
  await settle();
  expect(document.querySelector(".ws-wait-list")).toBeNull();
});

it("shows host memory waits without asking the owner or labelling another worker as waiting", async () => {
  const running: Wire = { phase: "execution", runtimeState: "EXECUTING", executionState: "running" };
  const pending: Wire = {
    ...running, warnings: ["waiting_for_memory"], waitReason: "Waiting for memory",
    orchestrationWaits: [
      { node: "a", assignmentRef: "w", revision: "3", reason: "memory_critical", nextActor: "runtime", resumeWhen: "memory_recovers" },
    ],
  };
  const workers = [worker({ status: "working" }), worker({ id: "sibling", status: "working" })];
  const waiting = world(pending, { workers, automatic: true });
  const resumed = world(running, { workers, automatic: true });
  const port = await mount(waiting, "/m/local/t/t/workers");
  expect(sideWord(view(waiting))).toBe("Waiting for memory");
  expect(view(waiting).fact).toMatchObject({ icon: "hourglass", text: "Waiting for memory" });
  expect(stateChip(model(waiting))).toMatchObject({ icon: "hourglass", text: "Waiting for memory" });
  expect(workerState(model(waiting).workers.find(w => w.id === "w")!)).toMatchObject({ icon: "hourglass", label: "Waiting for memory" });
  expect(model(waiting).running.map(w => w.id)).toEqual(["sibling"]);
  const disconnected = { ...waiting, machines: waiting.machines.map(machine => ({ ...machine, connection: "disconnected" as const })) };
  expect(model(disconnected).workers.every(w => !w.resourceWait)).toBe(true);
  expect(document.querySelector(".ws-wait-list")?.textContent).toContain("Resumes when memory pressure eases");
  port.emit(projection("2", resumed));
  await settle();
  expect(sideWord(view(resumed))).toBe("Working");
  expect(model(resumed).workers.every(w => workerState(w).spin)).toBe(true);
  expect(document.querySelector(".ws-wait-list")).toBeNull();
});

it("labels only the affected worker waiting for access and restores it when the wait ends", () => {
  const running: Wire = { phase: "execution", runtimeState: "EXECUTING", executionState: "running" };
  const pending: Wire = { ...running, orchestrationWaits: [
    { node: "a", assignmentRef: "w", revision: "3", reason: "access_wait", nextActor: "owner", resumeWhen: "owner_action" },
  ] };
  const workers = [worker({ status: "working" }), worker({ id: "sibling", status: "working" })];
  const waiting = world(pending, { workers, automatic: true });
  const resumed = world(running, { workers, automatic: true });
  expect(workerState(model(waiting).workers.find(w => w.id === "w")!)).toMatchObject({ icon: "hourglass", label: "Waiting for you" });
  expect(model(waiting).running.map(w => w.id)).toEqual(["sibling"]);
  expect(workerState(model(resumed).workers.find(w => w.id === "w")!).spin).toBe(true);
});

it("scripted: reads the same named waits again from a reconnect snapshot, and a wait that ended while it was down is gone", async () => {
  const pending: Wire = {
    phase: "execution", runtimeState: "EXECUTING", executionState: "running",
    orchestrationWaits: [
      { node: "a", revision: "3", assignmentRef: "asg-a", reason: "handoff", nextActor: "runtime", resumeWhen: "coordinator_handoff" },
      { node: "b", revision: "3", assignmentRef: null, reason: "dependency:a", nextActor: "task", resumeWhen: "dependency_completed" },
    ],
  };
  const names = () => [...document.querySelectorAll(".ws-wait-list > li")].map(row => row.querySelector("span")?.textContent);
  const p = await mount(world(pending), "/m/local/t/t/workers");
  expect(names()).toEqual(["a", "b"]);
  // The service stops and the store file is reopened: the connection drops and returns.
  p.emit({ kind: "connection", connection: { state: "disconnected", reason: "closed", at: null } });
  await settle();
  p.emit({ kind: "connection", connection: { state: "connected", reason: null, at: null } });
  p.emit(projection("2", world(pending)));
  await settle();
  expect(names()).toEqual(["a", "b"]);
  expect(document.querySelector(".ws-wait-list")?.textContent).toContain("a: handoff · Next: system · resumes when coordinator handoff");
  // The handoff was settled while the service was restarting: only the dependency wait remains.
  p.emit({ kind: "connection", connection: { state: "disconnected", reason: "closed", at: null } });
  await settle();
  p.emit({ kind: "connection", connection: { state: "connected", reason: null, at: null } });
  p.emit(projection("3", world({ ...pending, orchestrationWaits: [pending.orchestrationWaits![1]] })));
  await settle();
  expect(names()).toEqual(["b"]);
});

it("renders the wire rows a reopened store file produced (shared Rust fixture), before and after the end events", async () => {
  // `waits_are_rebuilt_from_a_reopened_store_file` (cortex-core) asserts that exactly these rows are what a real
  // service restart rebuilds from the store file; this test renders those same rows instead of an invented snapshot.
  type Waits = NonNullable<NonNullable<Wire>["orchestrationWaits"]>;
  const file = "crates/cortex-core/tests/fixtures/orchestration-waits-after-restart.json";
  const fixture = JSON.parse(readFileSync(existsSync(file) ? file : `../../${file}`, "utf8")) as { reopened: Waits; afterEnds: Waits };
  expect(fixture.reopened.map(w => w.node).sort()).toEqual(["a", "b", "d"]);
  const base: Wire = { phase: "execution", runtimeState: "EXECUTING", executionState: "running" };
  const names = () => [...document.querySelectorAll(".ws-wait-list > li")].map(row => row.querySelector("span")?.textContent).sort();
  const p = await mount(world({ ...base, orchestrationWaits: [] }), "/m/local/t/t/workers");
  expect(document.querySelector(".ws-wait-list")).toBeNull();
  // The service restarts: the connection returns with the snapshot rebuilt from the reopened store file.
  p.emit({ kind: "connection", connection: { state: "disconnected", reason: "closed", at: null } });
  await settle();
  p.emit({ kind: "connection", connection: { state: "connected", reason: null, at: null } });
  p.emit(projection("2", world({ ...base, orchestrationWaits: fixture.reopened })));
  await settle();
  expect(names()).toEqual(["a", "b", "d"]);
  const text = document.querySelector(".ws-wait-list")?.textContent ?? "";
  expect(text).toContain("a: handoff · Next: system · resumes when coordinator handoff");
  expect(text).toContain("b: dependency:a · Next: holding task · resumes when dependency completed");
  // Durable end events were written; after the next restart only the dependency wait is rebuilt.
  p.emit({ kind: "connection", connection: { state: "disconnected", reason: "closed", at: null } });
  await settle();
  p.emit({ kind: "connection", connection: { state: "connected", reason: null, at: null } });
  p.emit(projection("3", world({ ...base, orchestrationWaits: fixture.afterEnds })));
  await settle();
  expect(names()).toEqual(["b"]);
});

// The service side of a real restart, recorded verbatim by the Rust journeys `waits-restart-handoff-probe` and
// `waits-restart-outage-probe` (`crates/workspace-service/tests/support/waits_restart.rs`): a disposable service ran the real
// runtime with no-paid peers, was stopped, and a second service was bound on the same store files. Each recorded phase holds the
// service's own replies to the three reads (`tasks.get`, `tasks.page`, `tasks.board`). Here the real port answers the window
// from those replies, the connection drops and returns between phases as it does when the service restarts, and the screen
// is checked against the waits the service reported. The hop from the service socket through the native bridge is not part of
// this test; it is a scripted transport carrying recorded replies. Without the evidence directory the test is skipped and the
// release script reports it as not run.
const evidenceDir = process.env.CORTEX_WAITS_RESTART_EVIDENCE;
type WireWait = { node: string | null; reason: string; nextActor: string; resumeWhen: string; recheckAt?: string | null };
type Recorded = { phase: string; get: { data: { value: { orchestrationWaits?: WireWait[] } } } & Record<string, unknown>; page: unknown; board: unknown };
describe.each(["handoff", "outage"])("waits across a real service restart (recorded %s journey)", variant => {
  it.skipIf(!evidenceDir)("shows each phase's waits from the service's own replies and clears them after settlement", async () => {
    const evidence = JSON.parse(readFileSync(`${evidenceDir}/waits-restart-${variant}.json`, "utf8")) as { card: string; project: string; snapshots: Recorded[] };
    expect(evidence.snapshots.map(s => s.phase)).toEqual(expect.arrayContaining(["before-restart", "after-restart", "after-settlement"]));
    let at = 0;
    const phase = () => evidence.snapshots[at];
    const s = scriptedTransport({
      "service.capabilities": () => ({ methods: ["native.query", "native.board"] }),
      "projects.list": () => [{ projectId: evidence.project, displayName: "Waits", canonicalRoot: "/cedar", activation: { actorId: "native" } }],
      "capabilities.get": () => capabilitiesWire(["capabilities.get", "project.snapshot", "history.page"]),
      "native.board": () => phase().board,
      "native.query": raw => {
        const { operation } = raw as { operation: string };
        if (operation === "tasks.page") return phase().page;
        if (operation === "tasks.get") return phase().get;
        return { ...phase().get, data: { type: "history", value: { items: [], nextCursor: null, highWatermark: "0" } } };
      },
      "decisions.list": () => ({ items: [], nextCursor: null, highWatermark: "0" }),
    });
    history.replaceState(null, "", `/m/local/t/${evidence.card}/workers`);
    const root = document.createElement("div"); document.body.append(root);
    dispose = render(() => <Workspace port={createRealPort({ transport: s.transport, actorId: "native", registry: true })} />, root);
    const longSettle = async () => { for (let i = 0; i < 40; i++) await flush(); };
    await longSettle();
    const actor = (who: string) => who === "owner" ? "you" : who === "task" ? "holding task" : "system";
    const check = () => {
      const waits = phase().get.data.value.orchestrationWaits ?? [];
      const rows = [...document.querySelectorAll<HTMLElement>(".ws-wait-list > li")];
      expect(rows.map(row => row.querySelector("span")?.textContent), phase().phase).toEqual(waits.map(w => w.node ?? "Current step"));
      waits.forEach((w, i) => {
        expect(rows[i].textContent, `${phase().phase}: ${w.node}`).toContain(`${w.node ?? "Current step"}: ${w.reason.replace(/_/g, " ")} · Next: ${actor(w.nextActor)} · resumes when ${w.resumeWhen.replace(/_/g, " ")}`);
        // A scheduled time is shown exactly as the service reported it, and only when it reported one.
        expect(rows[i].querySelector("time")?.getAttribute("datetime") ?? null, `${phase().phase}: ${w.node} recheck`).toBe(w.recheckAt ?? null);
      });
    };
    check();
    expect(document.querySelector(".ws-wait-list")).not.toBeNull();
    for (let next = 1; next < evidence.snapshots.length; next++) {
      at = next;
      // The service restarted (or went on): the connection drops, returns, and the window reads the project again.
      s.send({ type: "connection", state: "disconnected", reason: "Machine service disconnected" });
      await longSettle();
      s.send({ type: "connection", state: "connected" });
      s.send({ type: "invalidated", projectId: evidence.project, source: "runtime" });
      s.send({ type: "refresh" });
      await longSettle();
      check();
    }
    expect(phase().phase).toBe("after-settlement");
    expect(document.querySelector(".ws-wait-list")).toBeNull();
    expect(s.calls.filter(c => c.operation === "native.query" && (c.message as { operation: string }).operation === "tasks.get")).toHaveLength(0);
  });
});

describe("a replan waiting for a cancelled worker to stop", () => {
  it("names the worker and the reason, never Working, and is not a recovery that waits for the owner", () => {
    const s = world(replan, { automatic: true, workers: [worker({ status: "cancelled", stopping: true, endedReason: "cancelled_by_coordinator" })] });
    const v = view(s);
    expect(v.task.status).not.toBe("needs_you");
    expect(v.unknown).toBe(true);
    expect(v.fact.text).toBe("Waiting for qa-engineer to stop");
    expect(sideWord(v)).toBe("Changing plan");
    expect(stateChip(model(s)).text).toBe("Changing the plan");
    expect(workerState(model(s).workers[0]).label).toBe("Stopping…");
    expect(stopReason("cancelled_worker_stopping:qa-engineer,backend-dev")).toBe("Waiting for qa-engineer and backend-dev to stop. The coordinator cancelled them to change the plan");
  });
  it("another recovery without a reason in an Automatic sprint reads as not confirmed, not as Working", () => {
    const v = view(world({ ...replan, waitReason: null, warnings: ["process_exit_pending"] }, { automatic: true }));
    expect(sideWord(v)).toBe("Not confirmed");
  });
  it("the conversation says who it waits for and why", async () => {
    await mount(world(replan, { workers: [worker({ status: "cancelled", stopping: true })] }));
    expect(document.querySelector(".ws-hold-quiet")?.textContent).toContain("Waiting for qa-engineer to stop. The coordinator cancelled it to change the plan.");
    expect(document.body.textContent).not.toContain("Working…");
  });
});

it("shows an explicit coordinator stop and its reason on the worker card", async () => {
  const w = worker({ id: "old", status: "cancelled", endedReason: "stopped_by_coordinator",
    stopReason: "The owner needs a different approach.", replacedIn: 2 });
  await mount(world(replan, { workers: [w] }), "/m/local/t/t/workers/old");
  const card = document.querySelector(".wcard[aria-selected='true']");
  expect(card?.textContent).toContain("Stopped by coordinator");
  expect(card?.textContent).toContain("The owner needs a different approach.");
  expect(workerState({ ...w, stopping: true }).label).toBe("Stopping…");
  expect(workerState({ ...w, stopUnconfirmed: true }).label).toBe("Stop not confirmed");
  expect(workerState({ ...w, endedReason: "stopped_by_owner" }).label).toBe("Cancelled");
});

describe("refused worker results", () => {
  it.each([false,true])("separates recorded partial work and current actors from refusal history (historical %s)", async earlier => {
    const refused = worker({id:"w1",status:"failed",superseded:earlier || undefined,
      result:{summary:"Updated the guide",objectiveStatus:"partial", remaining:["Run the integration check"],blockerDetail:"Missing fixture",
        outcome:"failed",checks:[{name:"Lint",outcome:"passed",detail:""},{name:"Integration",outcome:"not_run",detail:"Missing fixture"}]},
      resultRefusals:{count:3,code:"open_failed_check",codes:["check_blocker_required","open_failed_check"],missing:["Exact check receipt"]}});
    await mount(world({phase:"execution",runtimeState:"EXECUTING",executionState:"running"},
      {workers:[refused,worker({id:"w2",role:"implementer",status:"working"})]}),"/m/local/t/t/workers/w1");
    const card = document.querySelector<HTMLElement>(".ws-worker-result")!;
    expect(card.textContent).toContain(earlier ? "Earlier attempt · Partially delivered" : "Partially delivered");
    expect(card.textContent).toContain("Run the integration check");
    expect(card.textContent).toContain("Checks · 1 passed · 1 not run");
    expect(card.textContent).toContain("Working on this execution: Implementer");
    const history = card.querySelector("details")!;
    expect(history.open).toBe(false);
    expect(history.querySelector("summary")?.textContent).toContain("3 refusals");
    history.querySelector("summary")!.click();
    expect(history.open).toBe(true);
    expect(history.textContent).toContain("Exact check receipt");
  });
  it("keeps old refusals without a result or a confirmed actor factual", async () => {
    const refused = worker({id:"old",status:"failed",resultRefusals:{count:1,code:"omitted_failed_check"}});
    await mount(world({phase:"execution",runtimeState:"EXECUTING",executionState:"running"}, {workers:[
      refused,worker({id:"old-run",executionId:"old-execution",role:"old actor",status:"working"}),
      worker({id:"stale",role:"stale actor",status:"working",stale:true})]}),"/m/local/t/t/workers/old");
    const card = document.querySelector(".ws-worker-result")!;
    expect(card.textContent).toContain("Attempt ended without an accepted result");
    expect(card.textContent).toContain("No checks reported.");
    expect(card.textContent).toContain("No worker is confirmed working");
    expect(card.textContent).not.toMatch(/Partially delivered|Working on this execution|Waiting for you/);
  });
  it.each([false,true])("shows an observed pause only while connected and lists missing details once (offline %s)", async offline => {
    const w = worker({id:"old",status:"failed",resultRefusals:{count:1,code:"review_file_coverage_required",missing:["settings.ts (current complete read is missing)"]}});
    const s = world({phase:"paused",runtimeState:"PAUSED",executionState:"paused"}, {workers:[w]});
    const port = await mount(s,"/m/local/t/t/workers/old");
    if (offline) { port.emit({kind:"connection",connection:{state:"disconnected",at:null,reason:null}}); await settle(); }
    const card = document.querySelector(".ws-worker-result")!;
    expect(card.textContent).toContain(offline ? "No worker is confirmed working" : "Task paused.");
    expect(card.textContent?.match(/settings\.ts/g)).toHaveLength(1);
  });
  it.each(["decision","planning"])("shows the confirmed task state when there is no current worker (%s)", async phase => {
    const w = worker({id:"old",status:"failed",resultRefusals:{count:1,code:"omitted_failed_check"}});
    const s = world({phase:"planning",runtimeState:"PLANNING",executionState:"running"}, {workers:[w],decision:phase === "decision"});
    if (!s.sessions.length) s.sessions.push(emptySession("t"));
    s.sessions[0].plan = {revision:2,note:"",nodes:[]};
    await mount(s,"/m/local/t/t/workers/old");
    expect(document.querySelector(".ws-worker-result")?.textContent).toContain(phase === "decision" ? "Waiting for your answer." : "The coordinator is revising the plan.");
  });
  it("every refusal code the audit found reads in words, never generically", () => {
    for (const code of ["review_file_coverage_required", "command_not_settled", "review_predecessor_reports_required", "review_project_revision_changed",
      "failed_check_repair_required", "review_project_revision_unstable", "review_coverage_unfinished", "assignment_blocker_required", "report_sections_missing",
      "open_failed_check", "omitted_failed_check", "check_blocker_required"]) expect(refusalReason(code), code).not.toBe("the runtime refused it");
    expect(refusalReason("review_file_coverage_required", ["README.md (current complete read is missing or stale)"])).toBe("it had not read README.md in full");
    expect(refusalReason("report_sections_missing", ["Findings", "Checks"])).toBe("its report lacked the sections Findings and Checks");
  });
  it("a worker accepted after being sent back reads neutrally; one still refused reads as the problem with its earlier reasons", () => {
    const refusals = { count: 7, code: "review_file_coverage_required", codes: ["review_project_revision_changed", "review_file_coverage_required"], missing: ["README.md (current complete read is missing or stale)"] };
    expect(refusalLine(refusals, true)).toEqual({ tone: "muted", text: "Sent back 7 times before it was accepted (most recently: it had not read README.md in full). Nothing is needed from you." });
    expect(refusalLine(refusals, false)).toEqual({ tone: "st-bad", text: "Its result was refused 7 times: it had not read README.md in full. Earlier: the files changed while it reviewed." });
  });
});

describe("a review that cannot be completed", () => {
  const continuation = (patch: Partial<AutomaticContinuation>): AutomaticContinuation => ({ policy: "automatic_continuation", continuationCount: 9, lastContinuationReason: "review_incomplete", pause: null, ...patch });
  it("names the unreadable item and what the owner can do, and the attempts say what they went to", () => {
    const task = { automaticContinuation: continuation({ reviewDeadEnd: { item: "docs/local-task-execution.md", count: 2 } }), status: "working" as const, observedPhase: "review", archive: null };
    expect(reviewDeadEnd(task)).toBe("The reviewer cannot read docs/local-task-execution.md with its tools, so this review cannot be completed. Close as is, or change the file so it can be read.");
    expect(reviewDeadEnd({ ...task, automaticContinuation: continuation({ reviewDeadEnd: { item: "change_set", count: 3 } }) })).toContain("cannot read the full list of changed files");
    expect(reviewDeadEnd({ ...task, observedPhase: "verification" })).toBeNull();
    expect(attemptsSpentOn({ automaticContinuation: continuation({ spentOn: [{ reason: "review_incomplete", count: 7 }, { reason: "native_session_lost", count: 1 }] }) }))
      .toBe("The attempts went to: the review is incomplete (7 times); the engine session was lost (once).");
  });
  it("pins a card with Close as is, which the header brings into view", async () => {
    await mount(world({ phase: "review", runtimeState: "REVIEWING", executionState: "running",
      automaticContinuation: continuation({ reviewDeadEnd: { item: "README.md", count: 2 } }) }, { automatic: true }));
    const card = document.querySelector<HTMLElement>(".chat-review-hold")!;
    expect(card?.textContent).toContain("The reviewer cannot read README.md with its tools");
    expect(button(card, "Close as is…")).toBeTruthy();
    expect(button(document, "See what is needed")).toBeTruthy();
  });
});

describe("reason codes in words", () => {
  it("each code the audit found has its own sentence", () => {
    for (const code of ["native_answer_delivery_unconfirmed", "verification_failed", "verification_review_revision_changed", "project_revision_unavailable",
      "native_guidance_delivery_unknown", "unsafe_storage", "completion_unresolved_worker_check", "completion_dropped_failed_check", "completion_worker_check_unverified"]) {
      expect(stopReason(code), code).not.toBe(GENERIC_STATUS);
      expect(stopReason(code), code).not.toBe("The work could not be confirmed as complete");
    }
    expect(stopReason("lost_worker_action_outcome_unknown")).toBe("Whether an action of a lost worker finished is not known");
    expect(stopReason("coordinator_prompt_failed:RuntimeError")).toBe("The coordinator's engine failed while it was working");
    expect(plainReason("Coordinator_Prompt_Failed:runtimeerror")).toBe("The coordinator's engine failed while it was working");
    expect(plainReason("some_new_code:Detail")).toBe(GENERIC_STATUS);
    expect(inTask(GENERIC_STATUS)).toBe("This step stopped for a reason the app cannot describe");
  });
});

describe("failed attempts", () => {
  it("a named dead end, a replaced attempt and a stopping worker read as what they are", () => {
    expect(workerState(worker({ status: "failed", blockerKind: "other_role_work" })).label).toBe("Found problems");
    expect(workerState(worker({ status: "failed", blockerKind: "tool_unavailable" })).label).toBe("Could not run here");
    expect(workerState(worker({ status: "failed", superseded: true, replacedIn: 4 })).label).toBe("Replaced in plan v4");
    expect(workerState(worker({ status: "failed" })).label).toBe("Failed");
  });
  it("attempts of one plan step are grouped under the newest", () => {
    const groups = attemptsByNode([worker({ id: "c", node: "qa" }), worker({ id: "b", node: "docs" }), worker({ id: "a", node: "qa" }), worker({ id: "x" })]);
    expect(groups.map(g => [g.latest.id, g.earlier.map(w => w.id)])).toEqual([["c", ["a"]], ["b", []], ["x", []]]);
  });
  it("the Workers tab folds earlier attempts of a step under its newest", async () => {
    await mount(world({ phase: "execution", runtimeState: "EXECUTING", executionState: "running" }, {
      workers: [worker({ id: "w1", node: "qa", status: "failed", superseded: true, replacedIn: 2 }), worker({ id: "w2", node: "qa", status: "failed", blockerKind: "tool_unavailable" })] }), "/m/local/t/t/workers");
    const list = document.querySelector<HTMLElement>('[role="tablist"][aria-label="Workers"].wlist')!;
    const toggle = button(list, "Show 1 earlier attempt of this step")!;
    const attempt = (id: string) => list.querySelector<HTMLAnchorElement>(`[role="tab"][href$="/workers/${id}"]`);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(attempt("w2")?.textContent).toContain("Could not run here");
    expect(attempt("w1")).toBeNull();
    toggle.click(); await settle();
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(attempt("w1")?.textContent).toContain("Replaced in plan v2");
    expect(attempt("w2")?.textContent).toContain("Could not run here");
    toggle.click(); await settle();
    expect(attempt("w1")).toBeNull();
    expect(attempt("w2")).toBeTruthy();
  });
});

describe("See what is needed", () => {
  const hold: AutomaticQueue = { kind: "settlement_blocked", taskId: "t", code: "task_failed", reason: "The last run of this task ended as failed.", needsOwner: true,
    nextActor: "owner", ownerActions: ["allow_repair", "close_as_is"], asks: ["Let the agent repair it"], holdId: "h" } as AutomaticQueue;
  it("is offered with the pinned card it scrolls to", async () => {
    await mount(world({ phase: "failed", runtimeState: "FAILED", executionState: "failed" }, { hold }));
    expect(document.querySelector(".chat-review-hold")).toBeTruthy();
    expect(button(document, "See what is needed")).toBeTruthy();
  });
  it("is not offered while an open question hides the card and Answer already leads there", async () => {
    await mount(world({ phase: "waiting", runtimeState: "WAITING_USER", executionState: "waiting_user" }, { hold, decision: true }));
    expect(document.querySelector(".chat-review-hold")).toBeNull();
    expect(button(document, "Answer")).toBeTruthy();
    expect(button(document, "See what is needed")).toBeUndefined();
  });
});

it("shows the observed external run and check schedule only for the current assignment", async () => {
  const job = { runId: "ci-478", open: true, state: "pending", observedAt: 1760000000000,
    nextCheck: 1760000060000, deadline: 1760000600000 };
  const s = world({ phase: "execution", runtimeState: "EXECUTING", executionState: "running" }, {
    workers: [worker({ status: "working", externalWait: job }),
      worker({ id: "prior", status: "working", executionId: "previous", externalWait: { ...job, runId: "ci-old" } })],
  });
  await mount(s);
  const line = document.querySelector('[aria-label="External job"]')!;
  expect(line.textContent).toContain("ci-478");
  expect(line.textContent).toContain("Last confirmed state: pending");
  expect([...line.querySelectorAll("time")].map(t => t.dateTime)).toEqual(
    [job.observedAt, job.nextCheck, job.deadline].map(t => new Date(t).toISOString()));
  expect(document.body.textContent).not.toContain("ci-old");
});

it("keeps a finished external run in Work details without a scheduled recheck", async () => {
  const job = { runId: "ci-finished", open: false, state: "failure", observedAt: 1760000000000, nextCheck: null, deadline: 1760000600000 };
  await mount(world({ phase: "execution", runtimeState: "EXECUTING", executionState: "running" }, {
    workers: [worker({ externalWait: job })],
  }), "/m/local/t/t/workers/w");
  const line = document.querySelector('[aria-label="External job"]')!;
  expect(line.textContent).toContain("External job wait ended");
  expect(line.textContent).toContain("Last confirmed state: failure");
  expect(line.textContent).not.toMatch(/Next check|Deadline/);
});
