import { CopyButton } from "./message-copy";
import { createMemo, createSignal, createUniqueId, For, onCleanup, Show } from "solid-js";
import { draftNotice, WRITING_CHANGES } from "./copy";
import { GitLetter } from "./diff";
import type { CheckoutOperation, Commit, GitFile, ProjectRepo, RepoCheckout } from "@cortex/workspace-domain";
import { DIRTY, operationWord, pullResolving, STOPPED, stoppedPull, trackedChanges, updateBlocked } from "./git-actions-model";
import { useWs } from "./ctx";
import { A, Count, I, Keyed, MenuItem, place, Pop, useWantOverview } from "./kit";
import { ActionBar, revealCutIn, SectionHead, Toolbar } from "./layout";
import { conflictFacts, dirName, fileName, fileResolved, inConflict, mergeControls, worktreeRows, worktreeState, type WorktreeRow } from "./review-model";
import type { Route } from "./router";
import { sameBranch, type ProjectSummary } from "./selectors";

const COLS = "minmax(0,1.5fr) minmax(0,1fr) 100px 110px 28px";
const Row = (props: { path: string; status: string; children?: unknown }) => <>
  <GitLetter status={props.status} /><span class="p">{fileName(props.path)} <span class="dir">{dirName(props.path)}</span></span>
</>;

function FileRow(props: { f: GitFile; c: RepoCheckout; go: (path: string) => void }) {
  const ws = useWs();
  const staged = () => props.f.stage === "staged";
  return <div class="gf"><button class="ws-gf" onClick={() => props.go(props.f.path)}><Row path={props.f.path} status={props.f.status} /><Show when={props.f.filter}><span class="cap muted">{props.f.filter === "lfs" ? "Git LFS" : `Filter: ${props.f.filter}`}</span></Show></button>
    <span class="acts">
      <Show when={!staged()}><button data-tooltip="" class="ib" aria-label={`Revert ${fileName(props.f.path)}`} {...ws.needs("git_revert")} onClick={() => ws.open({ kind: "revert", checkoutId: props.c.id, path: props.f.path })}><I n="undo" s={14} /></button></Show>
      <button data-tooltip="" class="ib" aria-label={`${staged() ? "Unstage" : "Stage"} ${fileName(props.f.path)}`} {...ws.needs("git_stage")} onClick={() => ws.run({ type: "git_stage", checkoutId: props.c.id, path: props.f.path, staged: !staged() })}><I n={staged() ? "minus" : "plus"} s={14} /></button>
    </span></div>;
}

function Status(props: { repo: ProjectRepo; c: RepoCheckout; codeAt: (path: string) => void }) {
  const ws = useWs();
  const c = () => props.c;
  const task = createMemo(() => c().taskId ? ws.store.index().byId.get(c().taskId!) ?? null : null);
  const merge = () => { const t = task()?.task; return t && inConflict(t) ? t.merge : null; };
  // A pull (or the owner's own merge or rebase) stopped here: its conflicted files are listed apart, each marked resolved by staging it.
  const stopped = () => stoppedPull(c(), task()?.task);
  const conflicted = () => new Set(stopped()?.conflicts ?? []);
  const group = (stage: GitFile["stage"]) => c().files.filter(f => f.stage === stage && !(stage === "unstaged" && conflicted().has(f.path)));
  const staged = () => group("staged").length + (merge()?.files.filter(fileResolved).length ?? 0) + (merge()?.clean.length ?? 0);
  // Nothing staged means everything is committed, as in most Git tools: the button never sits dead beside a list of changes.
  const blocked = () => merge() ? "Resolve the conflict first" : stopped() ? STOPPED : !c().files.length ? "There are no changes to commit" : !c().draft.trim() ? "Write a commit message first" : undefined;
  const stagesAll = () => !merge() && group("staged").length === 0 && c().files.length > 0;
  const remote = () => !!props.repo.remote.trim();
  const noUpstream = () => c().upstream !== undefined ? !c().upstream : !props.repo.remote;
  const confirmPull = () => c().pullHandoffAvailable === true || (!noUpstream() && c().ahead > 0 && c().behind > 0);
  const pullBlocked = () => stopped() ? STOPPED : noUpstream() ? "No upstream is configured for this checkout" : !c().branch ? "This checkout is not on a branch (detached HEAD)" : trackedChanges(c()) ? DIRTY : undefined;
  const pull = () => { if (pullBlocked()) return; if (confirmPull()) ws.open({ kind: "pull", checkoutId: c().id, ...(c().taskId ? { taskId: c().taskId! } : {}) }); else ws.run({ type: "git_pull", checkoutId: c().id, mode: "merge", now: ws.store.clock() }); };
  const [writing, setWriting] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  let generation = 0;
  onCleanup(() => { generation++; });
  let commitButton: HTMLButtonElement | undefined, refreshButton: HTMLButtonElement | undefined, committing = false;
  // Staging and committing are one action: the button stays busy to the end, and neither a click nor Ctrl+Enter starts it twice.
  const commit = () => {
    if (blocked() || committing || ws.gate("git_commit")) return;
    const id = c().id, message = c().draft;
    generation++;
    setWriting(false);
    setNotice("");
    committing = true;
    void ws.busy(ws.run({ type: "git_commit", checkoutId: id, message, now: ws.store.clock() })
      .finally(() => { committing = false; }), commitButton);
  };
  const generate = async () => {
    if (writing() || committing || !c().files.length || ws.gate("git_draft")) return;
    const request = ++generation;
    const { id, branch, draft } = c();
    setWriting(true);
    setNotice("");
    const text = await ws.store.draftCheckoutCommit({ checkoutId: id });
    if (generation !== request) return;
    setWriting(false);
    if (c().id !== id || c().branch !== branch || c().draft !== draft) return;
    if (text?.message) void ws.run({ type: "git_draft", checkoutId: id, message: text.message });
    setNotice(draftNotice(text, !!text?.message, "Written from the changes. You can edit it."));
  };
  const last = () => props.repo.commits.find(x => x.branch === c().branch);
  const conflictTo = (): Route => ({ name: "task", machine: task()!.machine.id, task: task()!.id, tab: "changes", sub: "conflict" });
  // A disabled control refers to the checkout facts that explain its state.
  const facts = createUniqueId();
  const describe = (off: unknown) => off ? facts : undefined;
  return <aside class="side-pane" aria-label="Status" ref={revealCutIn}>
    <Toolbar small class="git-sum" label="Checkout status"
      mid={<span tabindex="0" data-tooltip="Commits ahead of and behind the base branch" id={facts} class="cap muted trunc tnum">{c().ahead} ahead, {c().behind} behind <span class="mono">{c().base}</span><Show when={remote() && noUpstream()}>, no upstream</Show></span>}
      end={<>
        {/* Git is read when this page opens, after the owner's own Git action and when a task's work moves; this reads it now. */}
        <button data-tooltip="Re-read local checkout status" class="btn git-cmd" aria-label="Refresh Git status" ref={refreshButton} onClick={() => void ws.busy(ws.store.refreshProjectFacts(props.repo.projectId, true), refreshButton)}><I n="refresh" /><span>Refresh</span></button>
        <Show when={remote()}>
        <button data-tooltip="Fetch from remote" class="btn git-cmd" aria-label="Fetch" {...ws.needs("git_fetch")} aria-describedby={describe(ws.gate("git_fetch"))} onClick={() => ws.run({ type: "git_fetch", projectId: props.repo.projectId, now: ws.store.clock() })}><I n="cloud" /><span>Fetch</span></button>
        <button data-tooltip="" class="btn git-cmd" data-why={pullBlocked()} aria-label={confirmPull() ? "Pull…" : "Pull"} {...ws.needs("git_pull")} aria-disabled={pullBlocked() || !ws.can("workspace.git_pull") ? "true" : undefined} aria-describedby={describe(pullBlocked() || !ws.can("workspace.git_pull"))} onClick={pull}><I n="download" /><span>{confirmPull() ? "Pull…" : "Pull"}</span></button>
        <button data-tooltip="" class="btn git-cmd" aria-label="Push" {...ws.needs("git_push")} aria-describedby={describe(ws.gate("git_push"))} onClick={() => ws.open({ kind: "push", checkoutId: c().id })}><I n="upload" /><span>Push</span></button>
        </Show>
      </>} />
    <div class="gscroll">
      <Show when={merge()}>{m => <>
        <SectionHead class="git-g" title="Conflicts" count={conflictFacts(m()).leftFiles} />
        <For each={m().files.filter(f => !fileResolved(f))}>{f => <A class="gf" to={conflictTo()}><Row path={f.path} status="C" /><span class="acts on"><span class="btn btn-line btn-sm">Resolve</span></span></A>}</For>
      </>}</Show>
      <Show when={stopped()?.conflicts.length}>
        <SectionHead class="git-g" title="Conflicts" count={stopped()!.conflicts.length} />
        <For each={stopped()!.conflicts}>{path => <div class="gf"><button class="ws-gf" onClick={() => props.codeAt(path)}><Row path={path} status="C" /></button>
          <span class="acts on"><button class="btn btn-line btn-sm" {...ws.needs("git_stage")} disabled={pullResolving(c())} onClick={() => ws.run({ type: "git_stage", checkoutId: c().id, path, staged: true })}>Mark resolved</button></span></div>}</For>
      </Show>
      <Show when={!noUpstream() && c().behind > 0}>
        <SectionHead class="git-g" title="Incoming commits" count={c().behind} />
        <For each={c().incoming ?? []}>{commit => <div class="gf">
          <span class="p trunc">{commit.subject}</span><span class="mono cap muted">{commit.sha}</span>
        </div>}</For>
        <Show when={c().incoming && c().behind > c().incoming!.length}>
          <div class="cap muted ws-pad">Showing {c().incoming!.length} of {c().behind} incoming commits.</div>
        </Show>
      </Show>
      <Show when={staged() > 0}><SectionHead class="git-g" title="Staged" count={staged()} /></Show>
      <For each={merge()?.files.filter(fileResolved) ?? []}>{f => <div class="gf"><Row path={f.path} status="M" /></div>}</For>
      <For each={merge()?.clean ?? []}>{f => <div class="gf"><Row path={f.path} status={f.status} /></div>}</For>
      <Keyed each={group("staged")} by={f => f.path}>{f => <FileRow f={f()} c={c()} go={props.codeAt} />}</Keyed>
      <Show when={group("unstaged").length > 0}><SectionHead class="git-g" title="Unstaged" count={group("unstaged").length} /></Show>
      <Keyed each={group("unstaged")} by={f => f.path}>{f => <FileRow f={f()} c={c()} go={props.codeAt} />}</Keyed>
      <Show when={group("untracked").length > 0}><SectionHead class="git-g" title="Untracked" count={group("untracked").length} /></Show>
      <Keyed each={group("untracked")} by={f => f.path}>{f => <FileRow f={f()} c={c()} go={props.codeAt} />}</Keyed>
      <Show when={c().files.length === 0 && !merge()}><div class="cap muted ws-pad">No uncommitted changes.</div></Show>
    </div>
    <div class="commit-box">
      <textarea class="inp" rows="2" aria-label="Commit message" placeholder="Commit message" value={c().draft} aria-describedby={`${facts}-draft`} onInput={e => { generation++; setWriting(false); setNotice(""); void ws.run({ type: "git_draft", checkoutId: c().id, message: e.currentTarget.value }); }} onKeyDown={e => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); commit(); } }} />
      <div class="cap muted" id={`${facts}-draft`} role="status">{writing() ? WRITING_CHANGES : notice()}</div>
      {/* Why Commit is off, or what it will take in, is said in the bar's own slot: the box never grows a line for it. */}
      <ActionBar place="card" class="commit-bar" hint={stagesAll() ? `Nothing is staged, so Commit includes all ${c().files.length} change${c().files.length === 1 ? "" : "s"}.` : undefined} start={<>
        <button class="btn btn-sm" aria-description={ws.t("generateCommit")} {...ws.needs("git_draft")} disabled={writing() || !c().files.length} onClick={generate}><I n="sparkles" s={12} />Generate</button>
        <button data-tooltip="" class="ib ws-ib" popovertarget="m-commit" aria-label="More commit options"><I n="more" s={14} /></button>
        <Pop id="m-commit" class="pop-up" align="up" label="Commit options"><MenuItem label="Amend last commit…" disabled={last() && c().draft.trim() ? undefined : "Write a message first"} needs="git_commit" onSelect={() => ws.open({ kind: "amend", checkoutId: c().id, message: c().draft, pushed: remote() && !!last()?.pushed })} /></Pop>
      </>}>
        <button class="btn btn-primary btn-sm" ref={commitButton} aria-disabled={blocked() ? "true" : undefined} data-why={blocked()} {...ws.needs("git_commit")} onClick={commit}>Commit<Show when={ws.keys("Ctrl+Enter")}>{k => <span class="key">{k()}</span>}</Show></button>
      </ActionBar>
    </div>
  </aside>;
}

function History(props: { repo: ProjectRepo; c: RepoCheckout }) {
  const ws = useWs();
  const [sha, setSha] = createSignal<string | null>(null);
  const selected = () => props.repo.commits.find(x => x.sha === sha()) ?? props.repo.commits[0];
  const title = (id: string | null) => id ? ws.store.index().byId.get(id)?.task.title ?? null : null;
  const row = (c: () => Commit) => <div class="hrow" role="option" tabindex="0" aria-selected={selected()?.sha === c().sha ? "true" : "false"} onClick={() => setSha(c().sha)} onKeyDown={e => { if (e.key === "Enter") setSha(c().sha); }}>
    <svg viewBox="0 0 56 34" aria-hidden="true"><For each={c().graph.paths}>{p => <path class={`g ${p.cls}`} d={p.d} />}</For><circle class={c().graph.dot.cls} cx={c().graph.dot.x} cy="17" r="3.5" /></svg>
    <span class="row hmsg"><span class="trunc">{c().message}</span><Show when={title(c().taskId)}>{t => <span class="tagc task"><I n="message" s={12} />{t()}</span>}</Show><For each={c().tags}>{tag => <span class="tagc w-wide">{tag}</span>}</For></span>
    <span class="cap muted trunc">{c().author}</span><span class="mono faint trunc">{c().sha}</span><span class="cap faint trunc">{c().when}</span>
  </div>;
  return <>
    {/* Kept by SHA: a fetch that adds a commit on top shifts every row, and each row must keep its node and focus. */}
    <div class="hist" role="listbox" aria-label="History"><Keyed each={props.repo.commits} by={x => x.sha}>{x => row(x)}</Keyed></div>
    <Show when={selected()}>{x => <div class="cdetail">
      <SectionHead class="cdetail-h" title={x().message}>
        <button class="btn btn-sm" {...ws.needs("revert_commit")} onClick={() => ws.open({ kind: "revert-commit", checkoutId: props.c.id, sha: x().sha, message: x().message })}>Revert commit…</button>
        <button class="btn btn-sm" {...ws.needs("create_branch")} onClick={() => ws.open({ kind: "branch", projectId: props.repo.projectId, at: x().sha })}>Create branch here</button>
        <CopyButton class="btn btn-sm" iconSize={12} label="Copy SHA" text={() => selected().sha} /></SectionHead>
      <div class="cap muted">{x().author}, {x().when}{title(x().taskId) ? `, in ${title(x().taskId)}` : ""}. {x().files} files, <span class="add">+{x().add}</span> <span class="del">−{x().del}</span>{props.repo.remote && !x().pushed ? ". Not pushed" : ""}</div>
    </div>}</Show>
  </>;
}

type Menu = { row: WorktreeRow };
/** GitHub CLI availability comes with the machine's overview, read when this item is first shown. Not known yet is not "missing". */
function PrItem(props: { taskId: string; blocked: string | undefined }) {
  const ws = useWs();
  useWantOverview();
  return <MenuItem icon="merge" label="Create PR…" disabled={props.blocked ?? (ws.machine().ghAvailable === false ? "Install and sign in to GitHub CLI (gh) to create a pull request" : undefined)} needs="integrate" onSelect={() => ws.open({ kind: "merge", taskId: props.taskId, how: "pr" })} />;
}

function Worktrees(props: { repo: ProjectRepo | null; summary: ProjectSummary; pick: (id: string) => void }) {
  const ws = useWs();
  const rows = createMemo(() => worktreeRows(ws.store.index(), props.summary, props.repo));
  const main = () => props.repo?.checkouts.find(c => c.kind === "main");
  const otherBranches = createMemo(() => {
    const occupied = new Set(props.repo?.checkouts.map(checkout => checkout.branch));
    return props.repo?.branches.filter(branch => !occupied.has(branch.name)) ?? [];
  });
  const [menu, setMenu] = createSignal<Menu | null>(null);
  let pop: HTMLDivElement | undefined;
  const open = (row: WorktreeRow, trigger: HTMLElement) => { setMenu({ row }); if (pop) { place(pop, trigger, "right"); pop.showPopover?.(); } };
  // The rows are rebuilt on every read; the open menu follows its row by key, so it acts on what the row holds now.
  const row = () => { const m = menu(); return m ? rows().find(r => r.key === m.row.key) ?? m.row : null; };
  const task = () => row()?.task ?? null;
  const c = () => row()?.checkout ?? null;
  const finished = () => { const t = task()?.task; return !!t && ["review", "ready_to_merge"].includes(t.status) ? undefined : "Available for a finished task"; };
  const mergeable = () => { const t = task()?.task; return t?.status === "ready_to_merge" && t.acceptance ? undefined : "Available in Ready to merge"; };
  const gr = (r: () => WorktreeRow) => <div class="gr" style={{ "--cols": COLS }}>
    <span class="trunc"><span class="mono ws-fg">{r().branch}</span><span class="sub">{r().path}</span></span>
    <span class="cap muted trunc"><Show when={r().task} fallback={r().label}>{v => <A class="lnk" to={{ name: "task", machine: v().machine.id, task: v().id }}>{r().label}</A>}</Show></span>
    <span class="cap tnum">{r().ahead === null ? "" : `${r().ahead} / ${r().behind}`}</span>
    <span><span class={`st ${r().state.tone}`}><I n={r().state.icon} s={12} class={r().state.spin ? "spin" : undefined} />{r().state.label}</span></span>
    <button data-tooltip="" class="ib ws-ib" aria-label={`Actions for ${r().branch}`} onClick={e => open(r(), e.currentTarget)}><I n="more" s={14} /></button>
  </div>;
  return <div class="hist" aria-label="Branches and worktrees">
    <Show when={main()}>{m => <>
      <SectionHead class="ws-wg" title="Project folder" />
      <div class="gt"><div class="gr" style={{ "--cols": COLS }}><span class="trunc"><span class="mono ws-fg">{m().branch}</span><span class="sub">{m().path}</span></span><span class="cap muted trunc">Git default branch</span><span class="cap tnum">{m().ahead} / {m().behind}</span><span><span class="st st-idle"><I n="file" s={12} />{m().files.length ? `${m().files.length} uncommitted` : "Clean"}</span></span>
        <button data-tooltip="" class="ib ws-ib" aria-label="Open the project folder" onClick={() => props.pick(m().id)}><I n="arrow-right" s={14} /></button></div></div>
    </>}</Show>
    <SectionHead class="ws-wg" title="Worktrees" count={rows().length} />
    <Show when={rows().length > 0} fallback={<div class="cap muted ws-pad">No worktrees in this project.</div>}><div class="gt"><Keyed each={rows()} by={r => r.key}>{r => gr(r)}</Keyed></div></Show>
    <Show when={otherBranches().length > 0}>
      <SectionHead class="ws-wg" title="Other branches" count={otherBranches().length} />
      <div class="gt"><For each={otherBranches()}>{b => <div class="gr" style={{ "--cols": COLS }}><span class="trunc"><span class="mono ws-fg">{b.name}</span><span class="sub">{b.where}</span></span><span class="cap muted trunc">{b.task ?? "None"}</span><span class="cap tnum">{b.ahead} / {b.behind}</span><span><span class="st st-idle">No checkout</span></span><span></span></div>}</For></div>
    </Show>
    <Pop id="m-worktree" class="pop-right" label="Worktree actions" ref={el => { pop = el; }}>
      <Show when={menu()}>
        <Show when={task()}>{v => <MenuItem icon="arrow-right" label="Open task" onSelect={() => ws.go({ name: "task", machine: v().machine.id, task: v().id })} />}</Show>
        <Show when={c()}>{x => <MenuItem icon="branch" label="Show in Git" onSelect={() => props.pick(x().id)} />}</Show>
        <MenuItem icon="terminal" label="Open worktree terminal" disabled="This service offers project shells only. Open the project terminal from its board." />
        <MenuItem icon="external" label={ws.externalLabel()} disabled={ws.noOpener("workspace.open_editor", "noExternal")} onSelect={() => { const x = c(); if (x) ws.run({ type: "open_editor", projectId: x.projectId, checkoutId: x.id }); }} />
        <Show when={task()}>{v => <>
          <div class="mi-sep"></div>
          <Show when={v().task.checkout.kind === "worktree" && !sameBranch(v().task, v().target)}>
            <MenuItem icon="refresh" label={`Update from ${v().target}…`} disabled={finished() ?? updateBlocked(c(), v())} needs="update_from_target" onSelect={() => ws.open({ kind: "update", taskId: v().id })} /></Show>
          <Show when={!sameBranch(v().task, v().target)}>
          <MenuItem icon="merge" label="Merge…" disabled={mergeable()} needs="integrate" onSelect={() => ws.open({ kind: "merge", taskId: v().id, how: "squash" })} />
          <Show when={props.repo?.remote.trim()}><PrItem taskId={v().id} blocked={mergeable()} /></Show>
          </Show>
        </>}</Show>
        <Show when={!task() && c()}>{x => <><div class="mi-sep"></div><MenuItem icon="plus" label="Attach as task" needs="attach_worktree" onSelect={() => ws.run({ type: "attach_worktree", checkoutId: x().id })} /></>}</Show>
        <div class="mi-sep"></div>
        <MenuItem icon="x" label="Delete worktree…" danger disabled={c() ? undefined : ws.t("noWorktreeRecord")} needs="delete_worktree" onSelect={() => ws.open({ kind: "delete", checkoutId: c()!.id })} />
      </Show>
    </Pop>
  </div>;
}

/** A folder without Git works everywhere else. Here it gets one calm offer, which asks before it creates anything. */
export function NoGit(props: { projectId: string }) {
  const ws = useWs();
  const create = () => ws.open({ kind: "confirm", title: "Create an empty Git repository?", action: "Create repository",
    note: "Runs git init in this project folder. Your files stay as they are, and nothing is committed or pushed.",
    go: () => ws.run({ type: "git_init", projectId: props.projectId, confirmed: true }).then(r => r.ok) });
  return <div class="note-panel"><I n="branch" class="faint" /><span class="w500">This project has no Git repository</span><span>Tasks, reviews and files work without it. Git adds history, branches and worktrees.</span>
    <button class="btn btn-line ws-mt8" {...ws.needs("git_init")} onClick={create}>Create empty repository</button></div>;
}

/**
 * A pull, or the owner's own merge or rebase, stopped in the checkout on view: what stopped it, and its two ways out. Continue
 * finishes it once every conflicted file is resolved and marked resolved; Abort returns the checkout exactly to where it was.
 */
export function StoppedPull(props: { checkout: RepoCheckout; op: CheckoutOperation }) {
  const ws = useWs();
  const word = () => operationWord(props.op);
  const left = () => props.op.conflicts.length;
  const [requesting, setRequesting] = createSignal(false);
  const held = () => requesting() || pullResolving(props.checkout);
  const resolve = async () => {
    const status = props.checkout.pullResolution;
    if (held() || status?.state !== "available" || ws.gate("git_pull_resolve")) return;
    setRequesting(true);
    try {
      await ws.run({ type: "git_pull_resolve", checkoutId: props.checkout.id, conflictId: status.conflictId, confirmed: true });
    } finally { setRequesting(false); }
  };
  const into = () => props.checkout.branch || props.op.branch || "this checkout";
  const go = () => ws.run({ type: "git_pull_continue", checkoutId: props.checkout.id, now: ws.store.clock() });
  const abort = () => ws.open({ kind: "confirm", title: `Abort the ${word()}?`, action: `Abort ${word()}`, danger: true,
    note: `Returns ${into()} to exactly where it was before the ${word()}: the same commit, staged files and tracked files. Any conflict you resolved here is discarded. Untracked files stay.`,
    go: () => ws.run({ type: "git_pull_abort", checkoutId: props.checkout.id, confirmed: true, now: ws.store.clock() }).then(r => r.ok) });
  const why = () => left() ? `Resolve ${left()} conflicting file${left() === 1 ? "" : "s"} and mark ${left() === 1 ? "it" : "them"} resolved first` : undefined;
  return <div class={`strip ${left() ? "bad" : "warn"}`} role="status"><I n="alert" s={14} class={left() ? "st-bad" : "st-warn"} />
    <span>{left() ? <>The {word()} into <span class="mono">{into()}</span> stopped at {left()} conflicting file{left() === 1 ? "" : "s"}. Open each one, keep what should stay, then Mark resolved. Nothing was stashed or reset.</> : <>Every conflict of the {word()} into <span class="mono">{into()}</span> is resolved. Continue to finish it.</>}</span>
    <span class="acts">
      <Show when={props.op.kind === "merge" && left() > 0 && props.checkout.pullResolution?.state === "available" && ws.can("workspace.git_pull_resolve")}>
        <button class="btn btn-primary btn-sm" disabled={held()} {...ws.needs("git_pull_resolve")} onClick={() => void resolve()}>Resolve conflicts with the configured model</button>
      </Show>
      <button class="btn btn-primary btn-sm" disabled={held()} aria-disabled={why() ? "true" : undefined} data-why={why()} {...(why() ? {} : ws.needs("git_pull_continue"))} onClick={() => { if (!why() && !held()) void go(); }}>Continue {word()}</button>
      <button class="btn btn-line btn-sm" disabled={held()} {...ws.needs("git_pull_abort")} onClick={abort}>Abort {word()}…</button></span></div>;
}

function PullResolutionNotice(props: { checkout: RepoCheckout; machine: string }) {
  const resolved = () => props.checkout.pullResolution;
  return <Show when={resolved() && resolved()!.state !== "available" && resolved()}>{r =>
    <div class={r().state === "failed" ? "strip bad" : "strip"} role={r().state === "failed" ? "alert" : "status"}>
      <span>{pullResolving(props.checkout) ? "Conflict resolution is in progress. Stop the resolving task before continuing or aborting the merge."
        : r().state === "resolved" ? "Conflicts were resolved and the merge was committed."
        : r().message || "Conflict resolution did not finish."}</span>
      <Show when={r().taskId}>{id => <A class="lnk" to={{ name: "task", machine: props.machine, task: id() }}>Open resolving task</A>}</Show>
    </div>
  }</Show>;
}

/** Status of one checkout on the left, history or branches on the right. */
export function GitView(props: { summary: ProjectSummary; repo: ProjectRepo | null; checkout: RepoCheckout | null; right: "history" | "branches"; onRight: (right: "history" | "branches") => void; onPick: (id: string) => void; codeAt: (path: string) => void }) {
  const ws = useWs();
  const task = createMemo(() => { const id = props.checkout?.taskId; return id ? ws.store.index().byId.get(id) ?? null : null; });
  const stuck = () => { const t = task(); return t?.task.merge && inConflict(t.task) && (ws.store.mode === "real" || t.task.conflict !== "resolving") ? t : null; };
  const stopped = () => stoppedPull(props.checkout, task()?.task);
  const projectId = () => props.summary.project.id;
  const read = () => ws.store.repositoryRead(projectId());
  const error = () => { const current = read(); return current?.status === "error" ? current.message : undefined; };
  const noGit = () => read()?.status === "not-a-repository" ||
    (!read() && (props.repo?.hasGit === false || (ws.store.mode === "demo" && props.summary.project.hasGit === false)));
  const showCheckout = () => !!props.checkout && !!props.repo && props.repo.hasGit !== false;
  return <Show when={!noGit()} fallback={<NoGit projectId={projectId()} />}>
    <Show when={error()}>{message => <div class={showCheckout() ? "strip bad" : "note-panel"} role="alert">
      <span>{message()}{showCheckout() ? " Showing the last known Git details." : ""}</span>
      <button class="btn btn-line btn-sm" onClick={() => ws.store.retryRepository(projectId())}>Retry</button>
    </div>}</Show>
    <Show when={showCheckout()} fallback={<Show when={!error()}><div class="note-panel" role="status">Loading repository…</div></Show>}>
    <Show when={stuck()}>{v => <div class="strip bad"><I n="alert" s={14} class="st-bad" /><span>Merging <span class="mono">{v().task.merge?.source}</span> into <span class="mono">{v().task.merge?.into}</span>: {conflictFacts(v().task.merge!).leftFiles} file{conflictFacts(v().task.merge!).leftFiles === 1 ? "" : "s"} with conflicts.</span>
      <span class="acts"><A class="btn btn-primary btn-sm" to={{ name: "task", machine: v().machine.id, task: v().id, tab: "changes", sub: "conflict" }}>{ws.store.mode === "real" ? "Open the conflict" : "Resolve"}</A><Show when={ws.store.mode !== "real" || mergeControls(v().task).handoff}><button class="btn btn-line btn-sm" {...ws.needs("resolve_with_cortex")} onClick={() => ws.open({ kind: "cortex", taskId: v().id })}>{ws.store.mode === "real" ? "Hand to the app…" : "Resolve automatically…"}</button></Show><Show when={ws.store.mode !== "real" || mergeControls(v().task).abort}><button class="btn btn-line btn-sm" {...ws.needs("abort_merge")} onClick={() => ws.run({ type: "abort_merge", taskId: v().id, now: ws.store.clock() })}>Abort merge</button></Show></span></div>}</Show>
    <PullResolutionNotice checkout={props.checkout!} machine={props.summary.machine.id} />
    <Show when={stopped()}>{op => <StoppedPull checkout={props.checkout!} op={op()} />}</Show>
    <div class="git-body">
      <Show when={!props.checkout?.unavailable} fallback={<div class="note-panel" role="status">Worktree unavailable. Restore the original checkout and refresh.</div>}>
        <Show when={props.checkout && JSON.stringify([props.checkout.id, props.checkout.branch])} keyed>{_key => <Status repo={props.repo!} c={props.checkout!} codeAt={props.codeAt} />}</Show>
      </Show>
      <section class="git-right" aria-label="History" ref={revealCutIn}>
        <Toolbar small class="chg-tools" start={<div class="seg" role="group" aria-label="Git view">
          <button aria-current={props.right === "history" ? "true" : "false"} onClick={() => props.onRight("history")}>History</button>
          <button aria-current={props.right === "branches" ? "true" : "false"} onClick={() => props.onRight("branches")}>Branches and worktrees</button>
        </div>} />
        <Show when={props.right === "history"} fallback={<Worktrees repo={props.repo} summary={props.summary} pick={props.onPick} />}><History repo={props.repo!} c={props.checkout!} /></Show>
      </section>
    </div>
  </Show></Show>;
}

/** Chooses which checkout the Code and Git views show. */
export function CheckoutButton(props: { repo: ProjectRepo; checkout: RepoCheckout; onPick: (id: string) => void }) {
  const ws = useWs();
  const main = () => props.repo.checkouts.filter(c => c.kind === "main");
  const trees = () => props.repo.checkouts.filter(c => c.kind === "worktree");
  const sub = (c: RepoCheckout) => { const v = c.taskId ? ws.store.index().byId.get(c.taskId) : null; return v ? `${v.task.title}, ${worktreeState(ws.store.state(), c).label.toLowerCase()}` : c.kind === "main" ? `${c.path}, ${c.files.length} uncommitted file${c.files.length === 1 ? "" : "s"}` : c.unavailable ? "Unavailable" : "No task"; };
  return <>
    <button class="scope-btn l-scope" popovertarget="m-checkout" aria-label={`Checkout: ${props.checkout.branch}`}><I n="branch" s={14} class="faint" /><span class="faint ws-w400 l-compact-hide">{props.checkout.kind === "main" ? "Project folder" : "Worktree"}</span><span class="mono trunc ws-scope">{props.checkout.branch}</span><I n="chevron-down" s={12} /></button>
    <Pop id="m-checkout" class="pop-anchor" align="left" label="Checkout" style={{ width: "320px" }}>
      <div class="mi-h">Project folder</div>
      <For each={main()}>{c => <MenuItem icon="folder" label={<span class="mono">{c.branch}</span>} sub={sub(c)} check={c.id === props.checkout.id} onSelect={() => props.onPick(c.id)} />}</For>
      <div class="mi-h">Worktrees</div>
      <For each={trees()}>{c => <MenuItem icon="branch" label={<span class="mono">{c.branch}</span>} sub={sub(c)} check={c.id === props.checkout.id} onSelect={() => props.onPick(c.id)} />}</For>
    </Pop>
  </>;
}

/** The Inspector's facts about the repository and the checkout in view. */
export function GitPanel(props: { summary: ProjectSummary; repo: ProjectRepo; checkout: RepoCheckout }) {
  const ws = useWs();
  const rows = createMemo(() => worktreeRows(ws.store.index(), props.summary, props.repo));
  const conflicts = () => rows().filter(r => r.state.label === "Conflict").length;
  const task = () => props.checkout.taskId ? ws.store.index().byId.get(props.checkout.taskId) ?? null : null;
  return <>
    <div class="ins-sec"><div class="ins-h"><span>Repository</span></div>
      <dl class="kv"><dt>Remote</dt><dd class="mono">{props.repo.remote}</dd><dt>Default</dt><dd class="mono">{props.summary.project.defaultBranch}</dd><dt>Worktrees</dt><dd>{rows().length}{conflicts() ? `, ${conflicts()} with a conflict` : ""}</dd></dl></div>
    <div class="ins-sec"><div class="ins-h"><span>This checkout</span></div>
      <dl class="kv"><Show when={task()}>{v => <><dt>Task</dt><dd>{v().task.title}</dd></>}</Show><dt>Branch</dt><dd class="mono">{props.checkout.branch}</dd><dt>Ahead</dt><dd>{props.checkout.ahead} of {props.checkout.base}</dd><Show when={props.checkout.behind > 0}><dt>Behind</dt><dd>{props.checkout.behind}</dd></Show>
        <Show when={task()?.task.merge && inConflict(task()!.task)} fallback={<><dt>Uncommitted</dt><dd>{props.checkout.files.length ? `${props.checkout.files.length} files` : "None"}</dd></>}><dt>Merge</dt><dd>In progress, {conflictFacts(task()!.task.merge!).leftFiles} file left</dd></Show></dl></div>
  </>;
}
