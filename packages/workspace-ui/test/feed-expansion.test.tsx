import { render } from "solid-js/web";
import { afterEach, expect, it, vi } from "vitest";
import { emptySession, emptyWorkspace, LOCAL_MACHINE_ID, type Activity, type CommandOutput, type CommandOutputRead, type Worker, type WorkspacePort } from "@cortex/workspace-domain";
import { KNOWN_CORTEX_TOOL_NAMES } from "@cortex/workspace-domain/tool-presentation";
import { isHiddenWorkerEvent } from "@cortex/workspace-domain/timeline-visibility";
import { Workspace } from "../src";
import { feedOf, isHiddenActivity, oneRowPerCall, STEP_PREFIX, toolLabel, viewOfActivity, viewOfText } from "../src/tool-names";
import { flush, projection, scriptedPort, withTask } from "./support";

let dispose: (() => void) | undefined;
afterEach(() => { dispose?.(); document.body.innerHTML = ""; localStorage.clear(); });
const settle = async () => { for (let i = 0; i < 8; i++) await flush(); };
async function mount(path: string, state: ReturnType<typeof emptyWorkspace>, readCommandOutput?: WorkspacePort["readCommandOutput"]) {
  state.machines[0].connection = "connected";
  const p = scriptedPort({ capabilities: { everything: true, operations: [] } });
  p.port.readCommandOutput = readCommandOutput;
  if (path.endsWith("/workers/cortex")) p.port.readWorkerActivity = async () => ({ activity: state.workers[0].activity });
  history.replaceState(null, "", path);
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={p.port} />, root);
  await settle(); p.emit(projection("1", state)); await settle();
  return p;
}
const live = (activity: Activity[], patch: Partial<Worker> = {}): Worker => ({ id: "w", taskId: "t", executionId: "e", role: "frontend-dev", status: "working", lane: "execution", goal: "Build", now: null, waitsFor: null, scope: [], route: null, attempt: null, elapsedMs: null, runningSince: null, context: null, usage: null, result: null, activity, ...patch });
const command = (sequence: number, status = "in_progress"): Activity => ({ sequence, kind: "command", text: `step ${sequence}`, at: null, args: JSON.stringify({ kind: "execute", title: "Bash", command: `step ${sequence}`, output: "ok", status }), command: { state: "native", exit: null, took: null, tail: "ok", reason: null } });
/** A reader scrolled away from the bottom, in a test DOM that has no layout. */
function readingAt(box: HTMLElement, position: number) {
  let top = position;
  Object.defineProperties(box, { clientHeight: { configurable: true, get: () => 400 }, scrollHeight: { configurable: true, get: () => 2000 }, scrollTop: { configurable: true, get: () => top, set: (v: number) => { top = v; } } });
  // The reader scrolled up there with the wheel: a scroll with no input is the engine's, and following pins the end again.
  box.dispatchEvent(new WheelEvent("wheel", { deltaY: -100 })); box.dispatchEvent(new Event("scroll"));
  return () => top;
}
const working = (title: string) => { const s = withTask(emptyWorkspace(), title); s.tasks[0].status = "working"; s.tasks[0].process = "live"; return s; };

it("shows paged batch reads without a failure and still names failed siblings", async () => {
  const state = working("Batched reads");
  const makeStep = (sequence: number, status: string, batchNotice?: string, failure?: string): Activity => ({
    sequence, kind: "tool", text: "Read batch", at: null,
    args: JSON.stringify({ callId: `batch-${sequence}`, title: "mcp.cortex.read_batch", status,
      batchNotice, failure, output: "Recorded batch output" }),
  });
  state.workers = [live([
    makeStep(1, "completed", "More pages to read (1)."),
    makeStep(2, "failed", "Results retained for a separate read (1).", "Failed: missing (read_report: not_found)."),
    makeStep(3, "failed", undefined, "No reads ran. read_report: calls[4].arguments.limit (number_out_of_bounds)."),
  ])];
  await mount(`/m/${LOCAL_MACHINE_ID}/t/t/workers/w`, state);
  document.querySelector<HTMLButtonElement>("button.fold")!.click();
  await settle();
  const rows = [...document.querySelectorAll<HTMLButtonElement>("button.step-row")];
  expect(rows).toHaveLength(3);
  for (const row of rows) row.click();
  await settle();
  const steps = rows.map(row => row.closest(".step")!);
  expect(rows[0].textContent).toContain("More to read");
  expect(steps[0].textContent).toContain("More pages to read (1).");
  expect(steps[0].querySelector(".st-bad")).toBeNull();
  expect(steps[1].textContent).toContain("Results retained for a separate read (1).");
  expect(steps[1].querySelector(".ws-step-failure")?.textContent).toContain("read_report: not_found");
  expect(rows[2].textContent).not.toContain("More to read");
  expect(steps[2].querySelector(".ws-step-failure")?.textContent).toContain("calls[4].arguments.limit");
});

it("only animates an unfinished tool run while its worker is not terminal", async () => {
  const state = working("Live");
  state.workers = [live([{ sequence: 1, kind: "tool", text: "Search", at: null,
    args: JSON.stringify({ kind: "search", title: "Search", status: "in_progress" }) }])];
  const p = await mount(`/m/${LOCAL_MACHINE_ID}/t/t/workers/w`, structuredClone(state));
  const fold = document.querySelector<HTMLButtonElement>("button.fold")!;
  expect(fold.querySelector(".spin")).not.toBeNull();
  state.workers[0].status = "cancelled";
  p.emit(projection("2", structuredClone(state))); await settle();
  expect(fold.querySelector(".spin")).toBeNull();
});

it("stops stale tool and command indicators when the worker becomes terminal", async () => {
  const state = working("Live");
  const running: Activity = { sequence: 1, kind: "command", text: "npm test", at: null,
    command: { state: "running", exit: null, took: null, tail: "", reason: null } };
  const pending: Activity = { sequence: 2, kind: "tool", text: "Search", at: null,
    args: JSON.stringify({ kind: "search", title: "Search", status: "in_progress" }) };
  state.workers = [live([running, pending])];
  const p = await mount(`/m/${LOCAL_MACHINE_ID}/t/t/workers/w`, structuredClone(state));
  const fold = document.querySelector<HTMLButtonElement>("button.fold")!;
  expect(fold.querySelector(".spin")).not.toBeNull();
  fold.click(); await settle();
  expect(document.querySelector(".steps .spin")).not.toBeNull();
  const row = document.querySelector<HTMLButtonElement>("button.step-row")!;
  row.click(); await settle();
  expect(document.querySelector(".steps")?.textContent).toContain("Waiting for output…");
  let version = 1;
  for (const status of ["cancelled", "failed", "completed"] as const) {
    state.workers[0].status = status;
    p.emit(projection(String(++version), structuredClone(state))); await settle();
    expect(fold.querySelector(".spin")).toBeNull();
    expect(document.querySelector(".steps .spin")).toBeNull();
    expect(document.querySelector(".steps")?.textContent).not.toContain("Waiting for output…");
    expect(document.querySelector(".steps")?.textContent).not.toContain("Running");
  }
});

it("keeps a worker's block and step open, and the reader in place, while the block grows, rolls out of the window and finishes", async () => {
  const state = working("Live");
  state.workers = [live([1, 2, 3, 4, 5].map(n => command(n)))];
  const p = await mount(`/m/${LOCAL_MACHINE_ID}/t/t/workers/w`, structuredClone(state));
  const top = readingAt(document.querySelector<HTMLElement>(".stream")!, 300);
  const fold = document.querySelector<HTMLButtonElement>("button.fold")!;
  fold.click(); await settle();
  const step = [...document.querySelectorAll<HTMLButtonElement>("button.step-row")].at(-1)!;
  step.click(); await settle();
  expect(step.getAttribute("aria-expanded")).toBe("true");
  for (let n = 6; n <= 9; n++) {
    state.workers[0].activity = [...state.workers[0].activity.slice(1), command(n)];
    state.workers[0].activity[3] = command(5, "completed");
    p.emit(projection(String(n), structuredClone(state))); await settle();
    expect(document.querySelector("button.fold")).toBe(fold);
    expect(fold.getAttribute("aria-expanded")).toBe("true");
    expect(step.isConnected).toBe(true);
    expect(step.getAttribute("aria-expanded")).toBe("true");
    expect(document.querySelector('[aria-label="Command output"]')?.textContent).toBe("ok");
    expect(top()).toBe(300);
  }
  state.workers[0].status = "completed";
  p.emit(projection("10", structuredClone(state))); await settle();
  expect(fold.isConnected).toBe(true);
  expect(fold.getAttribute("aria-expanded")).toBe("true");
  expect(step.getAttribute("aria-expanded")).toBe("true");
  expect(top()).toBe(300);
});

it("keeps a Conversation fold and step open while the step's recorded status changes", async () => {
  const state = working("Main");
  const session = emptySession("t");
  const step = (status: string, output?: string) => STEP_PREFIX + JSON.stringify({ callId: "c1", title: "Bash", kind: "execute", command: "npm test", status, output });
  session.timeline = [{ id: "history:a:1", kind: "fold", text: "Ran 1 command", steps: [step("in_progress")] }];
  state.sessions = [session];
  const p = await mount(`/m/${LOCAL_MACHINE_ID}/t/t`, structuredClone(state));
  const top = readingAt(document.querySelector<HTMLElement>(".timeline")!, 300);
  const fold = document.querySelector<HTMLButtonElement>("button.fold")!;
  fold.click(); await settle();
  const row = document.querySelector<HTMLButtonElement>("button.step-row")!;
  row.click(); await settle();
  session.timeline = [{ id: "history:a:1", kind: "fold", text: "Worked 3s, ran 1 command", steps: [step("completed", "ok"), STEP_PREFIX + JSON.stringify({ callId: "c2", title: "Read", kind: "read", path: "a.py" })] }];
  p.emit(projection("2", structuredClone(state))); await settle();
  expect(document.querySelector("button.fold")).toBe(fold);
  expect(fold.getAttribute("aria-expanded")).toBe("true");
  expect(document.querySelector("button.step-row")).toBe(row);
  expect(row.getAttribute("aria-expanded")).toBe("true");
  expect(document.querySelector('[aria-label="Command output"]')?.textContent).toBe("ok");
  expect(top()).toBe(300);
});

it("gives a block the same identity when its first steps roll away or older steps load above it", () => {
  const step = (sequence: number) => ({ sequence, kind: "tool", text: "Read", at: null });
  const ids = new Map<number, string>();
  const key = (list: number[]) => feedOf(list.map(step), ids).map(x => x.key);
  const first = key([3, 4, 5]);
  expect(key([4, 5, 6])).toEqual(first);
  expect(key([1, 2, 3, 4, 5, 6, 7])).toEqual(first);
});

it("merges one call's updates into one row at the first update's place", () => {
  const update = (sequence: number, status: string) => ({ sequence, kind: "tool", text: "Read", at: sequence, toolCallRef: "c1", args: JSON.stringify({ status }) });
  const merged = oneRowPerCall<{ sequence: number; kind: string; text: string; at: number; toolCallRef?: string; args?: string }>([update(1, "pending"), { sequence: 2, kind: "note", text: "Between", at: 2 }, update(3, "completed")]);
  expect(merged.map(a => a.sequence)).toEqual([1, 2]);
  expect(JSON.parse(merged[0].args!).status).toBe("completed");
  expect(oneRowPerCall([{ sequence: 1, kind: "tool", text: "Read", at: 1 }, { sequence: 2, kind: "tool", text: "Read", at: 2 }])).toHaveLength(2);
});

it("opens non-file calls even when no data was retained and preserves file detail", async () => {
  const state = working("Rows");
  state.workers = [live([
    { sequence: 1, kind: "tool", text: "Read", at: null, args: JSON.stringify({ kind: "read", title: "Read", path: "src/a.py" }) },
    { sequence: 2, kind: "tool", text: "mcp__codebase-memory-mcp__get_code_snippet", at: null, args: JSON.stringify({ kind: "other", title: "mcp__codebase-memory-mcp__get_code_snippet" }) },
    { sequence: 3, kind: "tool", text: "custom_unknown_tool", at: null, error: true },
    { sequence: 4, kind: "tool", text: "Tool activity", at: null, args: "{}" },
    command(5),
    { sequence: 6, kind: "edit", text: "Edit", at: null, args: JSON.stringify({ kind: "edit", title: "Edit", path: "b.py", oldText: "a", newText: "b" }) },
  ])];
  await mount(`/m/${LOCAL_MACHINE_ID}/t/t/workers/w`, structuredClone(state));
  document.querySelector<HTMLButtonElement>("button.fold")!.click(); await settle();
  const rows = [...document.querySelectorAll<HTMLElement>(".stream .step-row")];
  expect(rows.map(r => r.querySelector(".step-l")?.textContent)).toEqual(["Read", "Get Code Snippet", "Custom Unknown Tool", "Tool activity", "Shell", "Edit"]);
  expect(rows.map(r => r.tagName)).toEqual(["DIV", "BUTTON", "BUTTON", "BUTTON", "BUTTON", "BUTTON"]);
  for (const plain of rows.slice(0, 1)) { expect(plain.hasAttribute("aria-expanded")).toBe(false); expect(plain.getAttribute("tabindex")).toBeNull(); }
  expect(document.querySelector(".stream")!.textContent).not.toMatch(/mcp[._]|[a-z]+_[a-z]+_[a-z]+/);
});

it("never turns a machine name into a label", () => {
  for (const name of ["mcp__x__y_z", "mcp.server.some_tool", "get_code_snippet", "mcp__codebase_memory_mcp__get_code_snippet"]) {
    const views = [viewOfText(name), viewOfText(`${STEP_PREFIX}${JSON.stringify({ title: name, status: "failed" })}`), viewOfActivity({ sequence: 1, kind: "note", text: name, at: null })];
    for (const v of views) expect(`${v.label} ${v.target}`).not.toMatch(/mcp[._]|_/);
    expect(toolLabel(name)).not.toMatch(/mcp[._]|_/);
  }
});

it("shows and hides exactly what Paseo does", () => {
  const noise = ["agent_thought_chunk", "thought", "thinking", "reasoning", "wait", "wait_agent", "task_notification", "usage_update", "current_mode_update", "config_option_update", "available_commands_update", "session_info_update", "turn_started", "turn_complete"];
  for (const title of [...KNOWN_CORTEX_TOOL_NAMES, ...noise, "tools_discover", "toolsearch"].flatMap(n => [n, `mcp__cortex__${n}`]))
    expect(isHiddenActivity({ text: title })).toBe(isHiddenWorkerEvent({ title }));
  // Paseo judges the kind too: an untitled thought or context figure is not a step.
  for (const tool_kind of ["agent_thought_chunk", "usage_update"]) {
    expect(isHiddenWorkerEvent({ tool_kind })).toBe(true);
    expect(isHiddenActivity({ text: "Considering the plan", args: JSON.stringify({ title: "Tool activity", kind: tool_kind }) })).toBe(true);
  }
  expect(isHiddenActivity({ text: "Read", args: JSON.stringify({ title: "Read", kind: "read" }) })).toBe(false);
});

it.each(["Conversation", "worker", "coordinator activity"])("shows recorded details in %s", async surface => {
  const state = working("Tool details");
  localStorage.setItem("cw.ws.allTools", "true");
  const steps = [
    { title: "mcp__cortex__project_git", status: "completed", path: "." },
    { title: "Bash", kind: "execute", status: "pending", command: "npm test" },
    { title: "grep", kind: "search", query: "TODO", output: "", notice: "Only a clipped preview was retained." },
    { title: "web_fetch", status: "completed" },
    { title: "mcp__external__fetch", status: "completed" },
    { title: "mcp__cortex__result_submit", kind: "edit", output: "RESULT RECORDED", input: JSON.stringify({ report: "Report text", api_token: "tok-1234567890", request_key: "k1" }) },
    { title: "mcp__cortex__read_batch", kind: "read", status: "completed", input: JSON.stringify({ items: [{ tool: "read_report", report_id: "r_1" }] }), output: "{\"items\":[{\"ok\":true}]}" },
  ].map((d, i) => ({ ...d, callId: `tool:${i}` }));
  const session = emptySession("t");
  session.timeline = [{ id: "h", kind: "fold", text: "Worked", steps: steps.map(d => STEP_PREFIX + JSON.stringify(d)) }];
  state.sessions = [session];
  state.workers = [live(steps.map((d, i) => ({ sequence: i, kind: "tool", text: d.title, args: JSON.stringify(d), at: null })))];
  if (surface === "coordinator activity") {
    state.workers[0].id = "cortex";
    state.workers[0].role = "orchestrator";
  }
  const suffix = surface === "Conversation" ? "" : `/workers/${state.workers[0].id}`;
  await mount(`/m/${LOCAL_MACHINE_ID}/t/t${suffix}`, state);
  document.querySelector<HTMLButtonElement>("button.fold")!.click(); await settle();
  const rows = [...document.querySelectorAll<HTMLButtonElement>("button.step-row")];
  expect(rows).toHaveLength(7);
  for (const row of rows) row.click();
  await settle();
  const details = rows.map(row => row.parentElement!.textContent);
  expect(details[0]).toContain("No output was recorded.");
  expect(details[1]).toContain("Waiting for output");
  expect(details[2]).toContain("Recorded empty.");
  expect(details[2]).toContain("Only a clipped preview");
  expect(details[3]).toContain("No input was recorded.");
  expect(details[4]).toContain("No output was recorded.");
  // A runtime step or a batch shows its real input and output; only the credential-named argument is masked.
  expect(details[5]).toContain("RESULT RECORDED");
  expect(details[5]).toContain("Report text");
  expect(details[5]).toContain("request_key");
  expect(details[5]).toContain("[REDACTED]");
  expect(details[5]).not.toContain("tok-1234567890");
  expect(details[5]).not.toContain("Private or redacted");
  expect(details[6]).toContain("report_id");
  expect(details[6]).toContain("\"ok\":true");
  expect(document.body.textContent).not.toMatch(/Private or redacted|tok-1234567890/);
  for (const row of rows) {
    expect(row.parentElement!.querySelector('section[aria-label="Input"]')).not.toBeNull();
    expect(row.parentElement!.querySelector('section[aria-label="Output"]')).not.toBeNull();
  }
});

it.each([false, true])("reads command bytes only after expansion (worker: %s)", async worker => {
  const state = working("Command output"), session = emptySession("t");
  const ref = { attemptId: "xa_a", toolCallRef: "native-command:abc" };
  const call = { title: "mcp__cortex__outside_command", kind: "execute", callId: `cortex-broker:${ref.attemptId}:${ref.toolCallRef}`, commandOutputRef: ref };
  const apply = (done: boolean) => {
    const step = { ...call, status: done ? "failed" : "in_progress" };
    session.timeline = [{ id: "h", kind: "fold", text: "Worked", steps: [STEP_PREFIX + JSON.stringify(step)] }];
    state.sessions = [session];
    state.workers = [live([{ sequence: 1, kind: "command", text: step.title, at: null, args: JSON.stringify(step), commandOutputRef: ref }])];
  };
  apply(false);
  let settled = false;
  let unavailable = false;
  let failPage = true;
  const read = vi.fn(async ({ offset }: CommandOutputRead): Promise<CommandOutput> => {
    if (offset === 2 && failPage) { failPage = false; throw new Error("Disconnected"); }
    const later = offset === 2;
    return {
      operation: "outside_command", status: settled ? "failed" : "running", argv: ["tool", "two words"], cwd: "/fixture", exitCode: settled ? 7 : null, signal: null, failure: null,
      output: unavailable ? { state: "unavailable" } : !settled ? { state: "pending" } : { state: "available", encoding: "base64", chunk: later ? "n5iA" : "YfA=",
        offset: offset ?? 0, byteLength: later ? 3 : 2, totalBytes: 5, nextOffset: later ? null : 2,
        truncated: true, captureComplete: false, complete: false },
    };
  });
  const p = await mount(`/m/${LOCAL_MACHINE_ID}/t/t${worker ? "/workers/w" : ""}`, structuredClone(state), read);
  document.querySelector<HTMLButtonElement>("button.fold")!.click(); await settle();
  expect(read).not.toHaveBeenCalled();
  const row = document.querySelector<HTMLButtonElement>("button.step-row")!;
  row.click(); await settle();
  expect(read).toHaveBeenCalledExactlyOnceWith({ ...ref, taskId: "t", projectId: "p" });
  expect(row.parentElement?.textContent).toContain("Waiting for output");
  settled = true; apply(true);
  p.emit(projection("2", structuredClone(state))); await settle();
  expect(document.querySelector("button.step-row")).toBe(row);
  expect(read).toHaveBeenCalledTimes(2);
  const output = () => row.parentElement!.querySelector('[role=region][aria-label="Command output"]')?.textContent;
  const press = async (label: string) => { [...row.parentElement!.querySelectorAll("button")].find(b => b.textContent?.trim() === label)!.click(); await settle(); };
  expect(output()).toBe("a");
  expect(row.parentElement?.textContent).toContain("exit 7");
  await press("Load more output");
  expect(output()).toBe("a");
  expect(row.parentElement?.textContent).toContain("Only previously loaded text is shown.");
  await press("Retry output read");
  expect(read).toHaveBeenLastCalledWith({ ...ref, taskId: "t", projectId: "p", offset: 2 });
  expect(output()).toBe("a😀");
  expect(row.parentElement?.textContent).toContain("Output capture was truncated.");
  // A new open after cleanup must not reuse bytes from the previous open.
  row.click(); await settle();
  unavailable = true;
  row.click(); await settle();
  expect(row.parentElement?.textContent).toContain("Command output is unavailable.");
  expect(output()).toBeUndefined();
  expect(row.parentElement?.querySelector('[aria-label="Copy output (retained text)"]')).toBeNull();
});

it.each([false, true])("keeps an open command stable through refreshed running facts (worker: %s)", async worker => {
  const state = working("Delayed command output"), session = emptySession("t");
  const ref = { attemptId: "xa_a", toolCallRef: "native-command:pending" };
  let version = 1;
  const apply = (status: string, notice?: string) => {
    const step = { title: "mcp__cortex__outside_command", kind: "execute", callId: `cortex-broker:${ref.attemptId}:${ref.toolCallRef}`, commandOutputRef: ref, status, notice };
    session.timeline = [{ id: "h", kind: "fold", text: "Worked", steps: [STEP_PREFIX + JSON.stringify(step)] }];
    state.sessions = [session];
    state.workers = [live([{ sequence: 1, kind: "command", text: step.title, at: null, args: JSON.stringify(step), commandOutputRef: ref }])];
  };
  const running: CommandOutput = { operation: "outside_command", status: "running", argv: null, cwd: null, exitCode: null, signal: null, failure: null, output: { state: "pending" } };
  let finish!: (value: CommandOutput) => void;
  let reject!: (reason: Error) => void;
  const read = vi.fn<NonNullable<WorkspacePort["readCommandOutput"]>>()
    .mockResolvedValueOnce(running)
    .mockImplementation(() => new Promise((resolve, refuse) => { finish = resolve; reject = refuse; }));
  apply("in_progress");
  const p = await mount(`/m/${LOCAL_MACHINE_ID}/t/t${worker ? "/workers/w" : ""}`, structuredClone(state), read);
  const poll = async (status: string, notice?: string) => {
    apply(status, notice); p.emit(projection(String(++version), structuredClone(state))); await settle();
  };
  const fold = document.querySelector<HTMLButtonElement>("button.fold")!;
  fold.click(); await settle();
  const row = document.querySelector<HTMLButtonElement>("button.step-row")!;
  row.click(); await settle();
  const detail = () => row.parentElement!.querySelector(".ws-step-detail:has(section[aria-label=Output])")!;
  const button = () => detail().querySelector<HTMLButtonElement>(":scope > button")!;
  const opened = detail(), refresh = button();
  expect(read).toHaveBeenCalledTimes(1);
  expect(opened.textContent).toContain("Waiting for output…");
  await poll("in_progress");
  await poll("pending");
  await poll("in_progress", "Updated running facts");
  expect(read).toHaveBeenCalledTimes(1);
  expect(detail()).toBe(opened);
  expect(button()).toBe(refresh);
  expect(row.getAttribute("aria-expanded")).toBe("true");
  expect(fold.getAttribute("aria-expanded")).toBe("true");

  refresh.click(); await settle();
  expect(read).toHaveBeenCalledTimes(2);
  expect(button()).toBe(refresh);
  expect(refresh.disabled).toBe(true);
  expect(opened.textContent).toContain("Waiting for output…");
  expect(opened.textContent).not.toContain("Loading command input…");
  reject(new Error("Connection interrupted")); await settle();
  expect(opened.textContent).toContain("Command output could not be loaded.");
  expect(button().textContent).toBe("Retry output read");

  await poll("completed");
  expect(read).toHaveBeenCalledTimes(3);
  expect(detail()).toBe(opened);
  expect(opened.textContent).toContain("Waiting for output…");
  await poll("completed", "Updated completed facts");
  expect(read).toHaveBeenCalledTimes(3);
  finish({ ...running, status: "passed", exitCode: 0, output: { state: "available", encoding: "utf-8", chunk: "ready",
    offset: 0, byteLength: 5, totalBytes: 5, nextOffset: null, truncated: false, captureComplete: true, complete: true } });
  await settle();
  expect(detail()).toBe(opened);
  expect(opened.textContent).toContain("Command passed, exit 0");
  expect(opened.querySelector('[aria-label="Command output"]')?.textContent).toBe("ready");
  expect(row.getAttribute("aria-expanded")).toBe("true");
});
