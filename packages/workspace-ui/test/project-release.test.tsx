import { render } from "solid-js/web";
import { afterEach, expect, it, vi } from "vitest";
import { emptySession, emptyWorkspace, FEATURES, type ProjectCiRead, type ProjectReleasePolicy, type ProjectReleasePort, type ProjectReleaseProposal, type ProjectReleaseReview } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { createProjectReleasePort } from "../src/port/project-release";
import { flush, projection, scriptedPort, withTask } from "./support";

const digest = "a".repeat(64), archive = "b".repeat(64);
const req = { repositoryId: 501, workflowId: 601, job: "package", artifact: "candidate" };
const rule = { path: "RELEASE.md", line: 9, subject: "release" };
const policy: ProjectReleasePolicy = { reference: "refs/heads/main", sourceVersion: digest, checks: [req] };
const candidate: ProjectReleaseProposal = { revision: digest, policy, blockers: [], unmappedRules: [rule],
  discovery: { incomplete: false, rules: [{ path: rule.path, lines: [rule] }],
    workflows: [{ path: ".github/workflows/package.yml", jobs: [{ id: "build", name: "package", artifacts: [{ name: "candidate" }] }] }] } };
const designation = { policyId: "pr_" + digest, policyVersion: digest };
const approved = { designation, policy };
const available: ProjectCiRead = { blocked: null, qualification: { profile: "project_ci_v1", policy: designation,
  reference: policy.reference, state: "qualified", reason: null, checks: [{ requirement: req, status: "passed",
    observation: { ...req, jobId: 1204, reference: policy.reference, runId: 1001, attempt: 2, commit: "c".repeat(40),
      artifact: { id: 1304, name: "candidate", actionsArchiveSha256: archive } } }] } };

let dispose: (() => void) | undefined;
afterEach(() => { dispose?.(); document.body.replaceChildren(); localStorage.clear(); });
const settle = async () => { for (let i = 0; i < 5; i++) await flush(); };
function backend(initial: ProjectReleaseReview = { approved: null, proposal: candidate, changed: false }) {
  let state = initial;
  return { show: vi.fn(async () => state), propose: vi.fn(async () => candidate), approve: vi.fn(async () => { state = { approved, proposal: candidate, changed: false }; }),
    status: vi.fn(async (): Promise<ProjectCiRead> => ({ qualification: null, blocked: "project_release_policy_changed" })),
    observe: vi.fn(async () => available) };
}
async function mount(path: string, release: ProjectReleasePort, designated = false) {
  const store = scriptedPort({ capabilities: { everything: false, operations: [FEATURES.projectRelease, "tasks.create"] } });
  store.port.projectRelease = release;
  const state = withTask(emptyWorkspace(), "Verify published evidence");
  state.machines[0].connection = "connected";
  if (designated) Object.assign(state.tasks[0], { projectReleaseQualification: designation, status: "working", executionId: "we_a" });
  state.sessions = [emptySession(state.tasks[0].id)];
  history.replaceState(null, "", path);
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={store.port} />, root);
  await settle(); store.emit(projection("1", state)); await settle(); return store;
}
const button = (name: string) => [...document.querySelectorAll<HTMLButtonElement>("button")].find(b => b.textContent?.trim() === name);
const fill = async () => {
  const box = document.querySelector<HTMLTextAreaElement>('textarea[aria-label="Describe the task"]')!;
  box.value = "Prepare this release"; box.dispatchEvent(new Event("input", { bubbles: true })); await settle();
};
const choosePolicy = async () => {
  const s = document.querySelector<HTMLSelectElement>("select:has(option[value=project])")!;
  s.value = "project"; s.dispatchEvent(new Event("change", { bubbles: true })); await settle();
};

it("shows discovered jobs, artifacts and uncovered rules before one explicit revision-bound approval", async () => {
  const api = backend();
  await mount("/m/local/p/p/settings", api);
  expect(api.approve).not.toHaveBeenCalled();
  button("Review discovered checks")!.click(); await settle();
  expect(document.body.textContent).toContain("RELEASE.md:9");
  expect(document.body.textContent).toContain("candidate"); expect(document.body.textContent).toContain(digest);
  expect(button("Approve checks for this project")?.disabled).toBe(true);
  document.querySelector<HTMLInputElement>(".project-release input[type=checkbox]")!.click();
  button("Approve checks for this project")!.click(); await settle();
  expect(api.approve).toHaveBeenCalledExactlyOnceWith("p", digest, true);
  button("Review discovered checks")!.click(); await settle();
  expect(button("Approve checks for this project")).toBeUndefined();
  expect(document.body.textContent).toContain("These checks are already approved");
});

it("records only the saved designation and never reapproves it during task creation", async () => {
  const api = backend({ approved, changed: false, proposal: candidate });
  const store = await mount("/m/local/new?kind=task&project=p", api);
  expect(api.show).not.toHaveBeenCalled();
  await choosePolicy(); await fill();
  document.querySelector<HTMLButtonElement>('button[aria-label="Save draft"]')!.click(); await settle();
  expect(store.commands[0].payload).toMatchObject({ type: "create_task", projectReleaseQualification: designation });
  expect(store.commands[0].payload).not.toHaveProperty("releaseQualification");
  expect(api.approve).not.toHaveBeenCalled(); expect(api.observe).not.toHaveBeenCalled();
});

it("refuses stale policy reuse and does not silently save an ordinary draft", async () => {
  const api = backend({ approved, changed: true, proposal: candidate });
  const store = await mount("/m/local/new?kind=task&project=p", api);
  await choosePolicy(); await fill();
  document.querySelector<HTMLButtonElement>('button[aria-label="Save draft"]')!.click(); await settle();
  expect(document.body.textContent).toContain("Review the latest proposal");
  expect(store.commands).toHaveLength(0);
});

it("reads evidence only for designated tasks, naming the exact run, attempt, job and artifact", async () => {
  const api = backend();
  await mount("/m/local/t/t", api); expect(api.status).not.toHaveBeenCalled();
  dispose?.(); document.body.replaceChildren();
  await mount("/m/local/t/t", api, true);
  expect(api.status).toHaveBeenCalledWith("p", "t"); expect(api.observe).not.toHaveBeenCalled();
  button("Check existing CI results")!.click(); await settle();
  expect(api.observe).toHaveBeenCalledExactlyOnceWith("p", "t");
  const text = document.querySelector('[aria-label="Project release evidence"]')?.textContent;
  for (const detail of ["Qualified", "1001", "1204", "1304", archive, "c".repeat(40)]) expect(text).toContain(detail);
});

it("keeps incomplete discovery readable and rejects unverifiable positive replies", async () => {
  const request = vi.fn(async () => ({ ...candidate, policy: null, revision: null, discovery: null, blockers: ["source_unavailable"] }) as unknown);
  const port = createProjectReleasePort({ request });
  expect(await port.propose("p")).toMatchObject({ policy: null, blockers: ["source_unavailable"] });
  request.mockResolvedValue({ ...available, qualification: { ...available.qualification, checks: [{ requirement: req, status: "passed", observation: null }] } });
  await expect(port.status("p","t")).rejects.toThrow("incomplete");
  request.mockResolvedValue(available);
  expect(await port.observe("p","t")).toEqual(available);
  expect(request).toHaveBeenLastCalledWith("projectRelease.run", { projectId: "p", taskId: "t" });
});
