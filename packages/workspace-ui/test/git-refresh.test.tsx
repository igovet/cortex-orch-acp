import { render } from "solid-js/web";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { emptyWorkspace, LOCAL_MACHINE_ID, type GitFile, type ProjectRepo } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { createRealPort, FOCUS_STALE_MS, GIT_BACKGROUND_FETCH_MS, GIT_VISIBLE_REFRESH_MS, REPO_RETRY_MS } from "../src/port/real";
import { capabilitiesWire, scriptedTransport } from "./support";

let dispose = () => {};
beforeEach(() => { vi.useFakeTimers(); localStorage.clear(); sessionStorage.clear(); });
afterEach(() => { dispose(); document.body.innerHTML = ""; vi.useRealTimers(); });
const settled = () => vi.advanceTimersByTimeAsync(0);
const HOME = `/m/${LOCAL_MACHINE_ID}`, GIT = `${HOME}/p/p/git`;

it("refreshes cached Git on open, parked-tab return, return to the window and periodic reads while on view, without a manual action", async () => {
  const repo: ProjectRepo & { openBranch: string; defaultBranch: string } = {
    projectId: "p", remote: "", tree: [], sources: {}, commits: [], branches: [], fetchedAt: null,
    openBranch: "main", defaultBranch: "main",
    checkouts: [{ id: "p:main", projectId: "p", kind: "main", branch: "main", path: "/p", taskId: null,
      label: null, base: "main", ahead: 0, behind: 0, behindOf: {}, draft: "", sources: {}, updateConflict: null, files: [] }],
  };
  let files: GitFile[] = [], finish: ((reply: unknown) => void) | undefined, reads = 0, fail = false, failProduct = false;
  const fresh = () => ({ ok: true, result: { ...repo, checkouts: [{ ...repo.checkouts[0], files: [...files] }] } });
  const script = scriptedTransport({
    "service.capabilities": () => ({ methods: ["machine.call"], machine: true }),
    "projects.list": () => [{ projectId: "p", displayName: "Project", canonicalRoot: "/p", activation: null }],
    "capabilities.get": () => capabilitiesWire(["capabilities.get", "project.snapshot"]),
    "machine.call": message => {
      const { op } = message as { op: string };
      if (op === "repo.snapshot") { reads++; if (fail) throw new Error("offline"); return new Promise(resolve => { finish = resolve; }); }
      if (op === "product.read" && failProduct) throw new Error("unavailable");
      if (op === "product.read") return { ok: true, result: { hasGit: true, tasks: {}, sprints: [] } };
      return { ok: true, result: null };
    },
  });
  const port = createRealPort({ transport: script.transport, actorId: "a", registry: true });
  await port.query("capabilities.get", {});
  const first = port.query("project.facts", {});
  await settled(); finish!(fresh()); await first;
  const state = emptyWorkspace();
  state.machines[0].connection = "connected";
  state.projects.push({ id: "p", machineId: LOCAL_MACHINE_ID, name: "Project", repository: "/p",
    openBranch: "main", defaultBranch: "main", hasGit: true, activated: false });
  state.repos.push(repo);
  history.replaceState(null, "", HOME);
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={port} initial={{ state, version: "1", capabilities: { everything: true, operations: [] } }} />, root);
  await settled();
  const open = async (path: string) => { history.pushState(null, "", path); window.dispatchEvent(new PopStateEvent("popstate")); await settled(); };
  const shown = () => document.querySelector(".ws-pane:not([data-parked])")!.textContent!;
  const add = (path: string): GitFile => ({ path, status: "U", stage: "untracked", add: 1, del: 0, hunks: [] });

  files = [add("node_modules/.vite/vitest/hash/results.json")];
  await open(GIT); // The cache is less than three seconds old, but opening Git must still read.
  expect(reads).toBe(2);
  expect(shown()).toContain("No uncommitted changes.");
  finish!(fresh()); await settled();
  expect(shown()).toContain("results.json");
  expect(shown()).not.toContain("No uncommitted changes.");

  document.dispatchEvent(new KeyboardEvent("keydown", { key: "t", code: "KeyT", ctrlKey: true, bubbles: true }));
  await settled();
  files.push(add("external.txt"));
  const tabs = [...document.querySelectorAll<HTMLElement>('[role="tab"].ws-tab-name')];
  tabs[0].click(); await settled();
  expect(reads).toBe(3);
  expect(shown()).toContain("results.json");
  finish!(fresh()); await settled();
  expect(shown()).toContain("external.txt");

  files.push(add("focus.txt"));
  // Back to the window after a while in another one: Git is read again. Nothing is read while away.
  window.dispatchEvent(new Event("blur"));
  await vi.advanceTimersByTimeAsync(FOCUS_STALE_MS);
  expect(reads).toBe(3);
  window.dispatchEvent(new Event("focus")); await settled();
  expect(reads).toBe(4);
  finish!(fresh()); await settled();
  expect(shown()).toContain("focus.txt");

  files.push(add("periodic.txt"));
  // While the Git page is on view and the window focused, periodic reads use the same single-flight snapshot and publish its eventual reply.
  await vi.advanceTimersByTimeAsync(GIT_VISIBLE_REFRESH_MS);
  expect(reads).toBeGreaterThan(4);
  const pendingReads = reads;
  finish!(fresh()); await settled();
  expect(shown()).toContain("periodic.txt");
  expect(reads).toBe(pendingReads);

  fail = true;
  await open(HOME); await open(GIT);
  expect(shown()).toContain("periodic.txt"); // Failed refresh never erases confirmed changes.
  fail = false;
  await open(HOME); await open(GIT);
  finish!(fresh()); await settled();
  expect(shown()).toContain("periodic.txt");

  failProduct = true;
  await open(HOME); await open(GIT);
  expect(document.body.textContent).not.toContain("This project\'s data could not be read.");
  await open(HOME); await open(GIT);
  await open(HOME); await open(GIT);
  expect(document.body.textContent).toContain("This project's data could not be read.");
  expect(document.body.textContent).not.toContain("Not connected to the service.");
  expect(shown()).toContain("periodic.txt");
  failProduct = false;
  await open(HOME); await open(GIT);
  finish!(fresh()); await settled();
  expect(document.body.textContent).not.toContain("Workspace refresh failed.");
});

async function openUnknownGit(backgroundGitFetch = false) {
  const state = emptyWorkspace();
  state.machines[0].connection = "connected";
  state.projects.push({ id: "p", machineId: LOCAL_MACHINE_ID, name: "Project", repository: "/p",
    openBranch: "", defaultBranch: "", hasGit: true, activated: false });
  state.projects.push({ ...state.projects[0], id: "q", name: "Other", repository: "/q" });
  const pending = new Map<string, ((reply: unknown) => void)[]>();
  let blockProduct = false;
  const fetching: { projectId: string; resolve: (reply: unknown) => void }[] = [];
  const script = scriptedTransport({
    "service.capabilities": () => ({ methods: ["machine.call"], machine: true, backgroundGitFetch }),
    "projects.list": () => state.projects.map(p => ({ projectId: p.id, displayName: p.name, canonicalRoot: p.repository, activation: null })),
    "capabilities.get": () => capabilitiesWire(["capabilities.get", "project.snapshot"]),
    "machine.call": message => {
      const { op, projectId, params } = message as { op: string; projectId: string; params?: { action?: string } };
      if (op === "git" && params?.action === "fetch_background") return new Promise(resolve => fetching.push({ projectId, resolve }));
      if (op === "repo.snapshot") return new Promise(resolve => {
        pending.set(projectId, [...(pending.get(projectId) ?? []), resolve]);
      });
      if (op === "product.read" && blockProduct) return new Promise(() => {});
      if (op === "product.read") return { ok: true, result: { hasGit: true, tasks: {}, sprints: [] } };
      return { ok: true, result: null };
    },
  });
  const port = createRealPort({ transport: script.transport, actorId: "a", registry: true, localCode: backgroundGitFetch });
  await port.query("capabilities.get", {});
  const navigate = (path: string) => {
    history.pushState(null, "", path);
    window.dispatchEvent(new PopStateEvent("popstate"));
  };
  const show = () => document.querySelector(".ws-pane:not([data-parked])")!.textContent!;
  const finish = (id: string, reply: unknown) => pending.get(id)!.shift()!(reply);
  const loaded = (id: string, branch: string) => ({ ok: true, result: {
    projectId: id, hasGit: true, remote: "https://example.invalid/fixture.git", tree: [], sources: {}, commits: [], branches: [], fetchedAt: null,
    openBranch: branch, defaultBranch: branch, checkouts: [{ id: id + ":main", projectId: id, kind: "main", branch,
      label: null, path: "/" + id, taskId: null, base: branch, ahead: id === "p" ? 1 : 2, behind: 0, behindOf: {},
      draft: "", sources: {}, updateConflict: null, files: [] }],
  } });
  history.replaceState(null, "", GIT);
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={port} initial={{ state, version: "1", capabilities: { everything: true, operations: [] } }} />, root);
  return { port, pending, fetching, finish, navigate, show, loaded, block: () => { blockProduct = true; } };
}

it("fetches open projects on entry, focus and the three-minute interval without overlapping a pending fetch", async () => {
  const app = await openUnknownGit(true);
  await vi.advanceTimersByTimeAsync(60);
  app.finish("p", app.loaded("p", "main"));
  await settled();
  expect(app.fetching.map(f => f.projectId)).toEqual(["p"]);

  // Focus can arrive while a fetch is still pending. Do not start another one.
  await vi.advanceTimersByTimeAsync(FOCUS_STALE_MS);
  window.dispatchEvent(new Event("focus"));
  await settled();
  expect(app.fetching).toHaveLength(1);
  // Finish any concurrent snapshot, then let the successful fetch publish fresh facts.
  while (app.pending.get("p")?.length) app.finish("p", app.loaded("p", "main"));
  await settled();
  app.fetching[0].resolve({ ok: true, result: { fetched: true } });
  await settled();
  const behind = app.loaded("p", "main");
  Object.assign(behind.result.checkouts[0], { behind: 1, incoming: [{ sha: "abc123", subject: "New remote commit" }] });
  app.finish("p", behind);
  await settled();
  expect(app.show()).toContain("Incoming commits");
  expect(app.show()).toContain("New remote commit");
  expect(document.querySelector(".hg-sync")?.getAttribute("aria-label")).toBe("1 ahead, 1 behind");

  await vi.advanceTimersByTimeAsync(GIT_BACKGROUND_FETCH_MS - FOCUS_STALE_MS - 60);
  expect(app.fetching).toHaveLength(2);
  app.fetching[1].resolve({ ok: true, result: { fetched: false, reason: "host_busy" } });
  await settled();
  expect(app.show()).toContain("New remote commit");
  await vi.advanceTimersByTimeAsync(FOCUS_STALE_MS);
  window.dispatchEvent(new Event("focus"));
  await settled();
  expect(app.fetching).toHaveLength(3);
  app.fetching[2].resolve({ ok: true, result: { fetched: false, reason: "busy" } });
  await settled();

  app.navigate(HOME);
  await settled();
  await vi.advanceTimersByTimeAsync(GIT_BACKGROUND_FETCH_MS * 2);
  expect(app.fetching).toHaveLength(3);
});

it("publishes a slow Git reply for its own project despite an overlapping presentation read", async () => {
  const app = await openUnknownGit();
  await vi.advanceTimersByTimeAsync(60);
  expect(app.show()).toContain("Loading repository");
  expect(app.show()).not.toContain("No Git record");

  app.block();
  app.navigate(`${HOME}/p/q/git`);
  await vi.advanceTimersByTimeAsync(60);
  app.finish("p", app.loaded("p", "project-p"));
  await settled();
  expect(app.show()).not.toContain("project-p");
  app.finish("q", app.loaded("q", "project-q"));
  await settled();
  expect(app.show()).toContain("project-q");
  expect(document.querySelector(".hg-sync")?.getAttribute("aria-label")).toBe("2 ahead");
  app.navigate(GIT);
  await settled();
  expect(app.show()).toContain("project-p");
  expect(app.show()).not.toContain("project-q");
  expect(document.querySelector(".hg-sync")?.getAttribute("aria-label")).toBe("1 ahead");
});

it("shows a safe timeout reason, backs off, retries on demand and shows no repository only after confirmation", async () => {
  const app = await openUnknownGit();
  await vi.advanceTimersByTimeAsync(60);
  app.finish("p", { ok: false, code: "git_timeout", message: "private diagnostic" });
  await settled();
  expect(app.show()).toContain("Git took too long");
  expect(app.show()).not.toContain("private diagnostic");
  expect(app.show()).not.toContain("This project has no Git repository");
  await vi.advanceTimersByTimeAsync(REPO_RETRY_MS - 1);
  expect(app.pending.get("p")).toHaveLength(0);
  await vi.advanceTimersByTimeAsync(1);
  expect(app.pending.get("p")).toHaveLength(1);
  app.finish("p", { ok: true, result: null });
  await settled();
  expect(app.show()).toContain("Could not read the repository");
  const button = [...document.querySelectorAll<HTMLButtonElement>(".ws-pane:not([data-parked]) button")].find(b => b.textContent === "Retry");
  button!.click();
  await settled();
  expect(app.show()).toContain("Loading repository");
  expect(app.pending.get("p")).toHaveLength(1);
  app.finish("p", { ok: true, result: { ...app.loaded("p", "").result, hasGit: false } });
  await settled();
  expect(app.show()).toContain("This project has no Git repository");
});
