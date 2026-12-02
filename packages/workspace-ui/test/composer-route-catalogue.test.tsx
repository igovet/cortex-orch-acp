import { render } from "solid-js/web";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyWorkspace, LOCAL_MACHINE_ID, type CatalogueState, type MachineFacts } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { CATALOGUE_RETRY_MAX_MS, MODELS_POLL_MS, MODELS_WAIT_MS } from "../src/store";
import { projection, scriptedPort, withTask } from "./support";

/**
 * First launch on a clean profile (Codex available, coordinator gpt-6-luna / High): the machine's first settings read comes
 * before the engine's models do. The composer's switches and the inspector's "Route and access" must show the same task
 * settings (6 Luna, High) as soon as the models arrive, with no restart, no reopening of the task and no Start.
 */
const ROUTE = "xr_0e7f4901d6f4fb14504a6392";
const CODEX = "codex-acp";
let dispose: (() => void) | undefined;
beforeEach(() => { localStorage.clear(); sessionStorage.clear(); });
afterEach(() => { dispose?.(); dispose = undefined; document.body.innerHTML = ""; vi.useRealTimers(); });

const world = () => {
  const state = withTask(emptyWorkspace(), "Work");
  state.machines[0].connection = "connected";
  const c = state.machines[0].config;
  c.surfaces.user_defaults.coordinator = { engine: CODEX, model: "gpt-6-luna", effort: "high", parameters: {} };
  c.setup[CODEX].status = "connected";
  c.surfaces.routing.engines[CODEX].enabled = ["gpt-6-luna"];
  return state;
};
const base = world();
/** What the machine says: nothing offered yet, or the Codex list with luna; `phase` is its automatic setup, if one runs. */
function read(offered: boolean, phase?: string, catalogue?: CatalogueState): MachineFacts[] {
  const config = structuredClone(base.machines[0].config);
  if (offered) config.catalogue[CODEX].models = [{ id: "gpt-6-luna", routeId: ROUTE, label: "6 Luna", efforts: ["high"], observed: true }];
  if (phase) config.setup[CODEX].automaticPhase = phase;
  return [{ machineId: LOCAL_MACHINE_ID, engineUsage: [], patch: { config }, catalogue, options: {
    models: offered ? [{ id: ROUTE, label: "6 Luna", engine: "Codex", efforts: ["high"] }] : [], efforts: offered ? [{ id: "high", label: "High" }] : [],
    modes: [{ id: "guarded", label: "Guarded" }], languages: [{ id: "auto", label: "Auto" }] } }];
}

async function open(machine: (call: number) => MachineFacts[]) {
  const s = scriptedPort(); let calls = 0;
  s.port.query = (async (op: string) => op === "capabilities.get" ? { everything: true, operations: [] }
    : op === "project.snapshot" ? [projection("1", base)]
    : op === "machine.facts" ? machine(++calls) : []) as typeof s.port.query;
  history.replaceState(null, "", `/m/${LOCAL_MACHINE_ID}/t/t`);
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={s.port} />, root);
  for (let i = 0; i < 6; i++) await vi.advanceTimersByTimeAsync(0);
  return { root, reads: () => calls };
}
/** The two switches under the message field, and the inspector's coordinator row of the same draft. */
const shown = (root: HTMLElement) => ({
  model: root.querySelector('[aria-label^="Coordinator model:"]')?.getAttribute("aria-label") ?? null,
  effort: root.querySelector('[aria-label^="Reasoning effort:"]')?.getAttribute("aria-label") ?? null,
  inspector: [...root.querySelectorAll(".ins-sec")].find(e => e.querySelector(".ins-h")?.textContent === "Route and access")?.textContent ?? null,
});
const settled = (value: ReturnType<typeof shown>) => { expect(value.model).toBe("Coordinator model: 6 Luna"); expect(value.effort).toBe("Reasoning effort: High"); expect(value.inspector).toContain("6 Luna, High"); };

describe("composer switches and inspector of a task draft on a clean first launch", () => {
  it("waits while the engine's first-run setup runs, then shows 6 Luna and High in both switches and the inspector", async () => {
    vi.useFakeTimers();
    // The catalogue report says nothing is refreshing: only the engine's automatic setup (still connecting) is under way.
    let ready = false;
    const { root } = await open(() => ready ? read(true, undefined, { running: false, failed: [] }) : read(false, "connecting", { running: false, failed: [] }));
    expect(root.querySelector(".l-startup")?.textContent).toContain("Loading models…");
    ready = true;
    await vi.advanceTimersByTimeAsync(MODELS_POLL_MS * 2);
    for (let i = 0; i < 4; i++) await vi.advanceTimersByTimeAsync(0);
    expect(root.querySelector(".l-startup")).toBeNull();
    settled(shown(root));
  });

  it("updates an open draft in place when the models arrive after the wait ran out, without reopening or Start", async () => {
    vi.useFakeTimers();
    let ready = false;
    const { root } = await open(() => ready ? read(true, undefined, { running: false, failed: [] }) : read(false, "refreshing_models", { running: false, failed: [] }));
    await vi.advanceTimersByTimeAsync(MODELS_WAIT_MS + 1000);
    for (let i = 0; i < 4; i++) await vi.advanceTimersByTimeAsync(0);
    // The wait is over and the interface is open: the draft shows what is known, and says so in words instead of guessing.
    expect(root.querySelector(".titlebar")).toBeTruthy();
    const before = shown(root);
    expect(before.model).not.toBe("Coordinator model: 6 Luna");
    expect(before.inspector).toContain("gpt-6-luna, High");
    ready = true;
    await vi.advanceTimersByTimeAsync(3100 + 10);
    for (let i = 0; i < 4; i++) await vi.advanceTimersByTimeAsync(0);
    settled(shown(root));
  });

  it("reads again by itself when nothing was offered and nothing said why, so a later list reaches the draft", async () => {
    vi.useFakeTimers();
    let ready = false;
    // No refresh and no setup phase on the first read (the connection is made a moment later): not an answer to keep for good.
    const { root, reads } = await open(() => ready ? read(true, undefined, { running: false, failed: [] }) : read(false, undefined, { running: false, failed: [] }));
    expect(shown(root).model).toBe("Coordinator model: Unavailable");
    expect(shown(root).inspector).toContain("gpt-6-luna, High");
    ready = true;
    await vi.advanceTimersByTimeAsync(3100 + 10);
    for (let i = 0; i < 4; i++) await vi.advanceTimersByTimeAsync(0);
    expect(reads()).toBeGreaterThanOrEqual(2);
    settled(shown(root));
  });

  it("does not mask a route that is genuinely unavailable: it stays Unavailable, and the reads back off", async () => {
    vi.useFakeTimers();
    const { root, reads } = await open(() => read(false, undefined, { running: false, failed: [] }));
    await vi.advanceTimersByTimeAsync(CATALOGUE_RETRY_MAX_MS * 3);
    for (let i = 0; i < 4; i++) await vi.advanceTimersByTimeAsync(0);
    const now = shown(root);
    expect(now.model).toBe("Coordinator model: Unavailable");
    expect(now.effort).toBe("Reasoning effort: Unavailable");
    expect(now.inspector).toContain("gpt-6-luna, High");
    // 3s, 6s, ... doubling up to the bound: a handful of reads in fifteen minutes, never a tight loop.
    expect(reads()).toBeLessThan(15);
  });
});
