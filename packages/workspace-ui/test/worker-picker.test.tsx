import { render } from "solid-js/web";
import { afterEach, expect, it } from "vitest";
import { emptySession, emptyWorkspace, LOCAL_MACHINE_ID, type Worker } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { briefLine } from "../src/session";
import { flush, projection, scriptedPort, withTask } from "./support";

let dispose: (() => void) | undefined;
afterEach(() => { dispose?.(); document.body.innerHTML = ""; localStorage.clear(); });
const settle = async () => { for (let i = 0; i < 8; i++) await flush(); };

const LONG = `Owner request: the 'seen/read' status of tasks must be stored in the service database. ${"Today it lives only in each client's localStorage. ".repeat(12)}`;
const worker = (patch: Partial<Worker>): Worker => ({ id: "w", taskId: "t", executionId: "e", role: "frontend-dev", status: "working", lane: "execution", goal: LONG, now: null, waitsFor: null, scope: [], route: null, attempt: null, elapsedMs: null, runningSince: null, context: null, usage: null, result: null, activity: [], ...patch });

async function mount() {
  const state = withTask(emptyWorkspace(), "Fixture task");
  state.machines[0].connection = "connected";
  state.tasks[0].status = "working"; state.tasks[0].process = "live";
  state.workers = [worker({ id: "w" }), worker({ id: "v", status: "completed", goal: "Short goal" })];
  state.sessions = [emptySession("t")];
  const p = scriptedPort({ capabilities: { everything: true, operations: [] } });
  history.replaceState(null, "", `/m/${LOCAL_MACHINE_ID}/t/t/workers/w`);
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={p.port} />, root);
  await settle(); p.emit(projection("1", state)); await settle();
  return p;
}

it("clips a long brief to one clean line and keeps the whole text behind Full brief", () => {
  const line = briefLine(LONG);
  expect(line.length).toBeLessThanOrEqual(80);
  expect(line.endsWith("…")).toBe(true);
  expect(briefLine("  two\n\nlines  ")).toBe("two lines");
});

it("lists workers in a sheet, not a native select, with no raw brief outside the expand", async () => {
  await mount();
  expect(document.querySelector(".ws-worker-picker select")).toBeNull();
  const trigger = document.querySelector<HTMLButtonElement>(".ws-worker-picker-btn")!;
  expect(trigger.getAttribute("aria-haspopup")).toBe("dialog");
  const pop = document.querySelector<HTMLElement>(".ws-worker-pop")!;
  expect(pop.getAttribute("aria-label")).toBe("Choose a worker");
  const lines = [...pop.querySelectorAll(".wp-line")].map(e => e.textContent ?? "");
  expect(lines.length).toBeGreaterThan(0);
  expect(lines.every(l => l.length <= 80)).toBe(true);
  // The full brief is only in the collapsed details element of the long worker.
  expect(pop.querySelectorAll("details.wp-brief")).toHaveLength(1);
  expect(pop.querySelector("details.wp-brief")!.hasAttribute("open")).toBe(false);
  expect(pop.querySelector(".wp-close, [aria-label='Close workers']")).not.toBeNull();
});

it("brings the current worker's row into view when the sheet opens", async () => {
  await mount();
  const pop = document.querySelector<HTMLElement>(".ws-worker-pop")!;
  const current = pop.querySelector<HTMLElement>("[aria-current]")!;
  expect(current.getAttribute("data-worker")).toBe("w");
  let scrolled = 0;
  current.scrollIntoView = () => { scrolled++; };
  const ev = new Event("toggle"); Object.assign(ev, { newState: "open" });
  pop.dispatchEvent(ev);
  expect(scrolled).toBe(1);
});

it("opens a worker's activity from its row", async () => {
  await mount();
  document.querySelector<HTMLButtonElement>('.ws-worker-pop [data-worker="v"]')!.click();
  await settle();
  expect(location.pathname).toContain("/workers/v");
});
