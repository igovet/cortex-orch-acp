import { render } from "solid-js/web";
import { afterEach, expect, it, vi } from "vitest";
import { emptySession, emptyWorkspace, FEATURES, type ReleaseGateId, type ReleaseQualification, type WorkspacePort } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { flush, projection, scriptedPort, withTask } from "./support";

const required: ReleaseGateId[] = ["package_stamp", "generated_contracts", "pinned_dependencies", "no_paid_suite", "archive_build", "installed_desktop"];
const source = "1".repeat(64), archive = "2".repeat(64);
const passed: ReleaseQualification = { profile: "cortex_desktop_deb_v1", channel: "dev", state: "qualified",
  checkoutSourceDigest: source, sourceDigest: source, archiveSha256: archive, gates: required.map(id => ({ id, status: "passed" })) };
let dispose: (() => void) | undefined;
afterEach(() => { dispose?.(); document.body.replaceChildren(); localStorage.clear(); });
const settle = async () => { for (let i = 0; i < 5; i++) await flush(); };
const panel = () => document.querySelector('section[aria-label="Release verification"]');
async function mount(path: string, offered = true, readLog?: WorkspacePort["readReleaseLog"]) {
  const port = scriptedPort({ capabilities: { everything: false, operations: ["tasks.create", ...(readLog ? [FEATURES.releaseLog] : []), ...(offered ? [FEATURES.releaseQualification] : [])] } });
  port.port.readReleaseLog = readLog;
  const state = withTask(emptyWorkspace(), "Package task");
  state.machines[0].connection = "connected";
  state.sessions = [emptySession(state.tasks[0].id)];
  history.replaceState(null, "", path);
  const root = document.createElement("div");
  document.body.append(root);
  dispose = render(() => <Workspace port={port.port} />, root);
  await settle();
  port.emit(projection("1", state));
  await settle();
  let revision = 1;
  return { port, async show(qualification: ReleaseQualification) {
    port.emit(projection(String(++revision), { ...state, tasks: [{ ...state.tasks[0], releaseQualification: qualification }] }));
    await settle();
  } };
}

it("shows bound checks before a result exists, and withdraws qualification on missing or stale evidence", async () => {
  const { show } = await mount("/m/local/t/t");
  expect(panel()).toBeNull();
  await show(passed);
  expect(panel()?.textContent).toContain("Qualified");
  expect(panel()?.textContent).toContain(source);
  expect(panel()?.textContent).toContain(archive);
  expect(panel()?.querySelectorAll("li")).toHaveLength(6);
  await show({ ...passed, state: "blocked", reason: "source_changed", checkoutSourceDigest: "3".repeat(64), gates: required.map(id => ({ id, status: "not_run" })) });
  expect(panel()?.textContent).toContain("The source changed after verification.");
  expect(panel()?.textContent).toContain(source);
  expect(panel()?.textContent).toContain("3".repeat(64));
  expect(panel()?.textContent).not.toContain("Qualified");
  await show({ ...passed, gates: passed.gates.slice(0, -1) });
  expect(panel()?.textContent).toContain("Installed desktop package testsNo evidence recorded");
  expect(panel()?.textContent).not.toContain("Qualified");
  await show({ ...passed, archiveSha256: null });
  expect(panel()?.textContent).not.toContain("Qualified");
  await show({ ...passed, state: "blocked", reason: "checks_required", gates: [
    { id: "no_paid_suite", status: "failed" }, { id: "installed_desktop", status: "incomplete" },
  ] });
  expect(panel()?.textContent).toContain("Full no-paid test suiteFailed");
  expect(panel()?.textContent).toContain("Installed desktop package testsIncomplete");
});

it.each(["", "dev", "release"])("saves the selected release intent %s only when requested", async choice => {
  const { port } = await mount("/m/local/new?kind=task&project=p");
  const select = document.querySelector<HTMLSelectElement>("label.fld select")!;
  expect(select.value).toBe("");
  select.value = choice;
  select.dispatchEvent(new Event("change", { bubbles: true }));
  const input = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Describe the task"]')!;
  input.value = "Prepare the package";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  document.querySelector<HTMLButtonElement>('button[aria-label="Save draft"]')!.click();
  await settle();
  const command = port.commands[0]?.payload;
  expect(command?.type).toBe("create_task");
  if (choice) expect(command).toMatchObject({ releaseQualification: { profile: "cortex_desktop_deb_v1", channel: choice } });
  else expect(command).not.toHaveProperty("releaseQualification");
});

it("keeps the release selector off a machine without the profile", async () => {
  await mount("/m/local/new?kind=task&project=p", false);
  expect(document.querySelector("label.fld select")).toBeNull();
});

it("opens only the selected failure log and withdraws it when the evidence changes", async () => {
  const ref = { id: "a".repeat(64), sha256: "b".repeat(64), sizeBytes: 12 };
  const read = vi.fn().mockResolvedValue("private text");
  const { show } = await mount("/m/local/t/t", true, read);
  const failed: ReleaseQualification = { ...passed, state: "blocked",
    gates: [{ id: "no_paid_suite", status: "failed" }], diagnostics: { no_paid_suite: {
      exitCode: 101, rustFailures: [{ kind: "test", name: "store::rollback" }, { kind: "harness", name: "store_tests" }], logRef: ref,
    } } };
  await show(failed);
  expect(panel()?.textContent).toContain("store::rollback");
  expect(panel()?.textContent).toContain("store_tests");
  expect(read).not.toHaveBeenCalled();
  panel()!.querySelector("button")!.click();
  await settle();
  expect(read).toHaveBeenCalledWith("p", "t", ref);
  expect(panel()?.querySelector("pre")?.textContent).toBe("private text");
  await show({ ...failed, diagnostics: { no_paid_suite: { exitCode: 101 } } });
  expect(panel()?.textContent).toContain("Exit code 101");
  expect(panel()?.querySelector("button, pre")).toBeNull();
});
