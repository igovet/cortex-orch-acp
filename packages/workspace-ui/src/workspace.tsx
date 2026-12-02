import { CopyFeedback, createCopy } from "./message-copy";
import { createEffect, createMemo, createSignal, For, Match, on, onCleanup, Show, Switch, untrack, type Accessor, type JSX } from "solid-js";
import { capabilityOf, FEATURES, type WorkspaceCommand, type WorkspacePort, type WorkspaceState } from "@cortex/workspace-domain";
import { MachineBoard, ProjectPage, TaskMenu } from "./board";
import { UnsavedOnClose } from "./code";
import { ReviewDialogs, type WsDialog } from "./dialogs";
import { AttachmentViewer } from "./attachment-viewer";
import { nativeHistoryKey, shortcutKey } from "./markdown-field";
import { createBuffers } from "./editor-buffers";
import { QuestionNotifications } from "./notifications";
import { NewPage } from "./newtask";
import { TaskWorkspaceDock } from "./task-workspace";
import { CODE_LANGUAGE } from "./code-support";
import { installLinkSelection } from "./link-selection";
import { writeClipboard } from "./message-copy";
import { installSidebarSwipe } from "./sidebar-swipe";
import { workspaceCopy, type CopyKey } from "./copy";
import { useWs, WsContext, type DemoSlot, type Shell, type WindowChrome, type Ws } from "./ctx";
import { FrameMenus, Inspector, Nav, PhoneBar, PhoneConnection, PhoneDrawerHead, Terminal, TitleBar } from "./frame";
import { onScreen, ScreenActive, TabRetention, UnsentRegistry } from "./freshness";
import { Home } from "./home";
import { archiveBlocked } from "./git-actions-model";
import { I, keepInside, place } from "./kit";
import { ReasonTip, Strip } from "./layout";
import { Tooltip } from "./tooltip";
import { StartupScreen } from "./startup";
import { humanStatus, planningPlace, planningSprintOf, planningTaskOf } from "./selectors";

/** The runtime task planning a sprint, when it is a task (a legacy hidden planning run is not). */
const sprintPlanningTask = (state: WorkspaceState, sprintId: string) => { const s = state.sprints.find(x => x.id === sprintId); return s ? planningTaskOf(state, s) : null; };
/** The sprint a runtime task plans, or null for any other task (and for a legacy hidden planning run). */
const planningTaskSprint = (state: WorkspaceState, taskId: string) => { const s = planningSprintOf(state, taskId); return s && planningTaskOf(state, s) ? s : null; };
import { Archive } from "./archive";
import { MachineDialogs } from "./machine-dialogs";
import { SudoPrompts } from "./sudo-prompt";
import { OwnerActions } from "./owner-actions";
import { Inbox, NotFound } from "./pages";
import { EmptyUntilRead, projectsPending } from "./skeleton";
import { Help, Palette } from "./palette";
import { createPanels } from "./prefs";
import { createPress } from "./press";
import { acceptNeedsTick } from "./review-model";
import { parseRoute, type Route, type Router } from "./router";
import { TaskPage } from "./session";
import { reworkBinding, routeLabel, sessionModel } from "./session-model";
import { SettingsPage } from "./settings";
import { createSettingsState } from "./settings-state";
import { SprintPage } from "./sprint";
import { createWorkspaceStore, SAVE_ATTACHMENT, type StoreOptions } from "./store";
import type { FirstViewPort } from "./port/real";
import { createLocalDrafts } from "./local-drafts";
import { CloseDialog, ExternalDoneDialog } from "./task-chrome";
import { sprintView } from "./selectors";
import { tabTitle } from "./tabs";
import { createTheme, type Theme } from "./theme";
import { dropHover } from "./touch";
import { createTabs, parkPane, TabStrip } from "./workspace-tabs";
import { createUnseen } from "./unseen";
import type { SidebarPort } from "./sidebar-seen";
import "./fonts.css";
import "./mockup-styles.css";
import "./workspace.css";
import "./layout.css";
import "./phone.css";
import type { TerminalPort } from "./terminal-client";

const typing = (el: Element | null) => el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement
  || (el instanceof HTMLInputElement && !["checkbox", "radio", "button"].includes(el.type)) || (el as HTMLElement | null)?.isContentEditable === true;

function Content() {
  const ws = useWs();
  const route = () => ws.router.route();
  const knownMachine = () => { const r = route(); return !("machine" in r) || r.machine === null || ws.store.state().machines.some(m => m.id === r.machine); };
  const asProject = () => { const r = route(); return r.name === "project" ? r : null; };
  const asSprint = () => { const r = route(); return r.name === "sprint" ? r : null; };
  const summary = createMemo(() => {
    const r = asProject() ?? asSprint(), s = r ? ws.store.index().summaries.get(r.project) : undefined;
    return s && s.machine.id === r!.machine ? s : null;
  });
  const task = createMemo(() => { const r = route(); return r.name === "task" ? ws.store.index().byId.get(r.task) ?? null : null; });
  // Offline from the start nothing about the machine is known yet: no empty project list and no wrong-page error stand in for it.
  return <Show when={ws.store.ready()} fallback={<NotLoaded />}><Show when={knownMachine()} fallback={<NotFound message="This machine is not connected to this Workspace" />}>
    <Switch fallback={<NotFound message="This page does not exist" />}>
      <Match when={route().name === "home"}><Home /></Match>
      <Match when={route().name === "board" && (route() as Extract<Route, { name: "board" }>)}>{r => <MachineBoard route={r()} />}</Match>
      <Match when={route().name === "inbox"}><Inbox /></Match>
      <Match when={route().name === "archive"}><Archive /></Match>
      <Match when={route().name === "new" && (route() as Extract<Route, { name: "new" }>)}>{r => <NewPage route={r()} />}</Match>
      <Match when={route().name === "settings" && (route() as Extract<Route, { name: "settings" }>)}>{r => <SettingsPage route={r()} />}</Match>
      <Match when={asProject()}>
        <Show when={summary()?.project.id} keyed fallback={<NotFound message="This project is not on this machine" />}>
          {_ => <ProjectPage summary={summary()!} route={asProject()!} />}
        </Show>
      </Match>
      <Match when={asSprint()}>
        <Show when={summary()?.project.id} keyed fallback={<NotFound message="This project is not on this machine" />}>
          {_ => <Show when={asSprint()?.sprint} keyed>{__ => <SprintPage route={asSprint()!} summary={summary()!} />}</Show>}
        </Show>
      </Match>
      {/* Opens its sprint instead (TabBody); nothing of it shows as a task page meanwhile. */}
      <Match when={route().name === "task" && planningTaskSprint(ws.store.state(), (route() as Extract<Route, { name: "task" }>).task)}>{null}</Match>
      <Match when={route().name === "task"}>
        {/* A task is not "not on this machine" while a project's tasks are still being read: its conversation is loading. */}
        <Show when={task()?.id} keyed fallback={<EmptyUntilRead name="task" kind="conversation" pending={() => projectsPending(ws)} label="Loading the conversation…"><NotFound message="This task is not on this machine" /></EmptyUntilRead>}>{id => <TaskPage id={id} />}</Show>
      </Match>
    </Switch>
  </Show></Show>;
}

function NotLoaded() {
  const ws = useWs();
  return <div class="note-panel" role="status" aria-live="polite"><span class="w500">The workspace could not be loaded.</span>
    <Show when={ws.store.readIssue() ?? ws.store.connection().reason}>{why => <span>{humanStatus(why())}</span>}</Show>
    <button class="btn btn-line ws-mt8" onClick={() => void ws.store.reload()}>Try again</button>
  </div>;
}

function Receipt() {
  const ws = useWs();
  let timer: ReturnType<typeof setTimeout> | undefined;
  // Ordinary messages expire; retained worktree paths stay readable until dismissed or replaced.
  createEffect(on(ws.store.receipt, r => {
    clearTimeout(timer);
    if (r && !r.keptPaths?.length && !r.worktreeCleanupNotice) timer = setTimeout(() => ws.store.clearReceipt(), r.ok ? 3000 : 8000);
  }));
  createEffect(on(() => ws.router.route(), () => { if (ws.store.receipt()?.ok === false) ws.store.clearReceipt(); }, { defer: true }));
  const dismiss = () => { if (ws.store.receipt()) ws.store.clearReceipt(); };
  const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") dismiss(); };
  const onPointer = () => { if (ws.store.receipt()?.ok === false) dismiss(); };
  document.addEventListener("pointerdown", onPointer, true);
  document.addEventListener("keydown", onKey, true);
  onCleanup(() => { clearTimeout(timer); document.removeEventListener("pointerdown", onPointer, true); document.removeEventListener("keydown", onKey, true); });
  return <>
    <div class="ws-live" role="status" aria-live="polite">{ws.store.receipt()?.message ?? ""}</div>
    <Show when={ws.store.receipt()?.ok === false || ws.store.receipt()?.keptPaths?.length || ws.store.receipt()?.worktreeCleanupNotice}><div class="ws-receipt">{ws.store.receipt()!.message}<Show when={ws.store.receipt()?.keptPaths?.length || ws.store.receipt()?.worktreeCleanupNotice}><button class="btn btn-sm" onClick={dismiss}>Dismiss</button></Show></div></Show>
  </>;
}

/** A real service that cannot be reached is named, with a way to try again. There is nothing to fall back to. */
function ConnectionNotice() {
  const ws = useWs();
  const lost = () => { const s = ws.store.connection().state; return s === "unavailable" || s === "disconnected"; };
  return <Show when={lost()}><Strip class="ws-conn" role="alert" tone="info" icon={<I n="wifi-off" s={14} class="faint" />} action={<button class="btn btn-sm" onClick={() => void ws.store.reload()}>Retry</button>}>{ws.t("disconnected")}</Strip></Show>;
}

export type WorkspaceProps = StoreOptions & { notify?: import("./notification-target").Notify; openResultTarget?: Ws["openResultTarget"];
  /** Clicks on the host's desktop notifications, each opening its place. */
  notificationClicks?: import("./notification-target").NotificationClicks;
  /** The machine service's own notifications, when the host reaches a service that raises them. */
  notificationService?: import("./notification-target").NotificationService; port: WorkspacePort & { sidebar?: SidebarPort }; demo?: DemoSlot; chrome?: WindowChrome; terminal?: TerminalPort; voice?: import("./voice-client").VoicePort;
  /** A host notice, shown with the connection notice at the top of the main area so it never takes a frame row. */
  notice?: JSX.Element;
  /** The logo shown until the first coherent read. A host that already painted it hands over that element, so nothing is drawn twice. */
  logo?: JSX.Element;
  /** The shell around the interface. Without one it is the desktop, unchanged. */
  shell?: Shell;
  /** A theme the shell already holds, so one choice of theme is applied by one owner. */
  theme?: Theme;
  /** An authenticated native app profile or phone pairing, local to this device. */
  draftNamespace?: readonly string[] };
/** What a phone never offers, whatever the machine can do: a terminal, editing files, the system folder chooser, programs on the
 *  computer's own screen, and saving a file to disk. Code stays a viewer. */
export const PHONE_WITHHELD: readonly string[] = [FEATURES.terminal, FEATURES.editFiles, CODE_LANGUAGE, FEATURES.pickFolder, SAVE_ATTACHMENT, "workspace.open_editor", "workspace.open_vscode", "workspace.open_logs", "workspace.reveal_file"];
/** Words for a control that needs the machine while it is not connected. Nothing is queued, so nothing looks sent. */
export const OFFLINE_REASON = "Not connected to the machine. Nothing is sent until it is reachable again.";
/** What a tab keeps to itself besides its route. */
type TabLocal = {
  reworkIntent: Accessor<{ taskId: string } | null>; setReworkIntent: (value: { taskId: string } | null) => void;
  selected: Accessor<string | null>; select: (taskId: string | null) => void;
  codeLeft: Accessor<"files" | "search">; setCodeLeft: (left: "files" | "search") => void;
  codeMode: Accessor<"file" | "inline" | "split">; setCodeMode: (mode: "file" | "inline" | "split") => void;
};
function createTabLocal(): TabLocal {
  const [selected, select] = createSignal<string | null>(null);
  const [codeLeft, setCodeLeft] = createSignal<"files" | "search">("files");
  const [codeMode, setCodeMode] = createSignal<"file" | "inline" | "split">("file");
  const [reworkIntent, setReworkIntent] = createSignal<{ taskId: string } | null>(null);
  return { selected, select, codeLeft, setCodeLeft, codeMode, setCodeMode, reworkIntent, setReworkIntent };
}
type TabScoped = Pick<Ws, "router" | "machine" | "go" | "terminalAvailable" | "toggleTerminal" | "inspectable" | "selected" | "select" | "codeLeft" | "setCodeLeft" | "codeMode" | "setCodeMode" | "newItem" | "reworkIntent" | "returnForRework" | "dismissRework">;

/** A restored or released tab builds its screen only when shown. */
type TabCheck = (check: () => boolean) => () => void;
function TabBody(props: { make: () => Ws; shown: Accessor<boolean>; unsent: TabCheck; retain: TabCheck }) {
  const ws = props.make();
  // Redirects replace the entry, so Back never lands on a page that bounces forward again.
  createEffect(() => {
    const r = ws.router.route();
    if (r.name === "root") ws.go({ name: "home", machine: ws.machine().id }, { replace: true });
    else if (r.name === "project" && r.view === null) ws.go({ ...r, view: "board" }, { replace: true });
    // A sprint's planning task has no page of its own: any address of it opens its sprint, at its conversation or workers.
    else if (r.name === "task") { const sprint = planningTaskSprint(ws.store.state(), r.task); if (sprint) ws.go(planningPlace(r.machine, sprint, r), { replace: true }); }
  });
  // What this tab shows, while it is on view: one project's facts, or its Git data too. The port reads in the background
  // only what some screen on view holds; opening one reads it once, and a parked tab shown again reads again.
  const interest = createMemo(() => {
    if (!props.shown()) return null;
    const r = ws.router.route();
    const project = r.name === "project" || r.name === "sprint" ? r.project : r.name === "task" ? ws.store.state().tasks.find(t => t.id === r.task)?.projectId : undefined;
    if (!project) return null;
    const git = (r.name === "project" && ["code", "git", "worktrees"].includes(r.view ?? "")) || (r.name === "task" && (r.tab === "changes" || r.tab === "code"));
    // The task on view (its page, the one previewed on a board, or the task planning the sprint on view) is the only one
    // whose worker rows and conversation are read.
    const task = r.name === "task" ? r.task : r.name === "project" ? ws.selected() ?? "" : r.name === "sprint" ? sprintPlanningTask(ws.store.state(), r.sprint) ?? "" : "";
    const conversation = (r.name === "task" && !r.tab) || (r.name === "sprint" && r.tab === "planning");
    return `${git ? "git" : "facts"}|${project}|${task}|${conversation}`;
  });
  createEffect(on(interest, key => {
    if (!key) return;
    const [kind, project, task, conversation] = key.split("|");
    onCleanup(ws.store.interest(project, kind as "facts" | "git", task || undefined, conversation === "true"));
  }));
  // A preview belongs to the view it was made in.
  createEffect(on(() => ws.router.path(), () => ws.select(null), { defer: true }));
  return <WsContext.Provider value={ws}><ScreenActive.Provider value={props.shown}><UnsentRegistry.Provider value={props.unsent}><TabRetention.Provider value={props.retain}>
    <Content />
    <Show when={ws.terminalAvailable()}><Terminal /></Show>
  </TabRetention.Provider></UnsentRegistry.Provider></ScreenActive.Provider></WsContext.Provider>;
}

// Keep the view and its DOM for quick switches, but do not retain all visited histories
// (and their old store snapshots) just because their routes are still in the strip.
const RECENT_PANES = 3;
function canReleasePane(r: Route) {
  switch (r.name) {
    case "home": case "board": case "inbox": case "archive": return true;
    case "project": return r.view === "board" || r.view === "list";
    case "task": return !r.tab || r.tab === "workers" || r.tab === "changes";
    default: return false;
  }
}
function TabPane(props: { id: number; shown: Accessor<boolean>; recent: Accessor<readonly number[]>; mayRelease: () => boolean;
  make: () => Ws; unsent: TabCheck; retain: TabCheck; keepFocus: () => boolean; home: () => HTMLElement | undefined }) {
  let pane!: HTMLDivElement, last: HTMLElement | null = null;
  const [mounted, setMounted] = createSignal(untrack(props.shown));
  createEffect(on(props.shown, shown => {
    if (shown) setMounted(true);
    parkPane(pane, !shown);
    if (shown && !props.keepFocus()) queueMicrotask(() => {
      if (props.shown() && pane.isConnected) (last?.isConnected ? last : props.home())?.focus({ preventScroll: true });
    });
  }, { defer: true }));
  createEffect(on(props.recent, recent => {
    if (!props.shown() && !recent.includes(props.id) && mounted() && props.mayRelease()) {
      // The pane remains as a route slot, not a reference to the detached screen.
      last = null;
      setMounted(false);
    }
  }));
  return <div ref={pane} class="ws-pane" role="tabpanel" aria-labelledby={`ws-tab-${props.id}`} data-parked={props.shown() ? undefined : ""} onFocusIn={e => { last = e.target as HTMLElement; }}>
    <Show when={mounted()}><TabBody make={props.make} shown={props.shown} unsent={props.unsent} retain={props.retain} /></Show>
  </div>;
}

/** The approved Workspace frame, on whatever port it is given. It has no backend of its own and no way to pick one. */
export function Workspace(props: WorkspaceProps) {
  onCleanup(installLinkSelection(document, writeClipboard));
  const press = createPress();
  onCleanup(press.dispose);
  const around: Shell = props.shell ?? { kind: "desktop" };
  const phone = around.kind === "phone" ? around : undefined;
  // The shell may supply a JSX getter. Sidebar availability belongs to the same port the store negotiates.
  const port = props.port;
  (port as Partial<FirstViewPort>).declareConversationViews?.();
  const store = createWorkspaceStore(port, { now: props.now, initial: props.initial, track: press.track, ...(phone ? { withhold: PHONE_WITHHELD } : {}) });
  const tabs = createTabs(props.shell && props.draftNamespace ? JSON.stringify(props.draftNamespace) : undefined);
  // The phone shell marks the root, so its touch sizes apply there and nowhere else.
  if (phone) {
    document.documentElement.dataset.shell = "phone";
    onCleanup(() => { delete document.documentElement.dataset.shell; });
  }
  const [drawer, setDrawer] = createSignal(false);
  const router = tabs.active;
  // What is on view in the active tab counts as seen; the sidebar marks every other change until it is opened.
  const unseen = createUnseen({ index: store.index, ready: store.ready, read: store.readProjects, route: () => router.route(), shared: port.sidebar, settled: store.projectSettled });
  const locals = new Map<number, TabLocal>();
  const localOf = (id: number) => { let held = locals.get(id); if (!held) { held = createTabLocal(); locals.set(id, held); } return held; };
  const [taskWorkspaceDock, setTaskWorkspaceDock] = createSignal<HTMLElement>();
  const narrowQuery = typeof window.matchMedia === "function" ? window.matchMedia("(max-width: 819.98px)") : undefined;
  const [narrow, setNarrow] = createSignal(!!narrowQuery?.matches);
  const drawerMode = () => !!phone || narrow();
  const onNarrow = () => { setNarrow(!!narrowQuery?.matches); if (!drawerMode()) setDrawer(false); };
  narrowQuery?.addEventListener("change", onNarrow);
  const desktopPanels = createPanels();
  const panels = { ...desktopPanels, toggleSidebar: () => drawerMode() ? setDrawer(open => !open) : desktopPanels.toggleSidebar() };
  const sidebarOwner = {};
  // Drawer navigation never changes the saved wide-layout sidebar preference.
  createEffect(() => panels.yieldSidebar(sidebarOwner, drawerMode() ? "room" : null));
  onCleanup(() => { narrowQuery?.removeEventListener("change", onNarrow); panels.yieldSidebar(sidebarOwner, null); });
  const theme = props.theme ?? createTheme();
  const demo = props.demo;
  const drafts = new Map<string, string>();
  const localDrafts = props.draftNamespace ? createLocalDrafts(props.draftNamespace) : undefined;
  const unique = () => demo?.unique() ?? (globalThis.crypto?.randomUUID?.() ?? `${Date.now().toString(36)}${Math.random().toString(36).slice(2)}`).slice(0, 8);
  const [closing, setClosing] = createSignal<string | null>(null);
  const [externalClose, setExternalClose] = createSignal<"external" | "already_in_target" | null>(null);
  // Who opened the close dialog hears its refusals (a pinned decision keeps them in its card).
  let closeRefused: ((message: string) => void) | undefined;
  const [paletteOpen, setPaletteOpen] = createSignal(false);
  const [helpOpen, setHelpOpen] = createSignal(false);
  const [menuSprint, setMenuSprint] = createSignal<{ id: string; projectId: string }>();
  const [menuTask, setMenuTask] = createSignal<string | null>(null);
  const [dialog, setDialog] = createSignal<Exclude<WsDialog, { kind: "attachment" }> | null>(null);
  // A viewer opened from a form must leave the form mounted beneath it.
  const [attachment, setAttachment] = createSignal<Extract<WsDialog, { kind: "attachment" }> | null>(null);
  const settings = createSettingsState();
  const buffers = createBuffers({ read: store.readFile, lease: store.codeLease, taskTitle: id => store.index().byId.get(id)?.task.title, remember: store.rememberSource });
  const [closingWindow, setClosingWindow] = createSignal(false);
  createEffect(() => buffers.setAutosave(panels.autosave()));
  const chrome = props.chrome;
  chrome?.guardClose(() => {
    if (buffers.unsaved().length) { setClosingWindow(true); return true; }
    const waiting = buffers.hasPendingLease();
    const released = buffers.releaseAll();
    if (waiting && chrome.closeNow) { void released.then(() => chrome.closeNow?.()); return true; }
    return false;
  });
  // A browser has no asking dialog of its own to offer, only this.
  const leaving = (e: BeforeUnloadEvent) => { if (buffers.unsaved().length) e.preventDefault(); };
  window.addEventListener("beforeunload", leaving);
  onCleanup(() => window.removeEventListener("beforeunload", leaving));
  let rowTrigger: HTMLElement | undefined;
  let taskMenu: HTMLDivElement | undefined, shell!: HTMLDivElement, main!: HTMLElement;

  /** Everything that follows the route, for the frame (the active tab) and for each tab's own content. */
  const scopedTo = (tabRouter: Router, local: () => TabLocal, state: Accessor<WorkspaceState>): TabScoped => {
    const route = () => tabRouter.route();
    const machine = createMemo(() => {
      const r = route(), machines = state().machines;
      const wanted = "machine" in r && r.machine ? r.machine : panels.lastMachine();
      return machines.find(m => m.id === wanted) ?? machines.find(m => m.id === panels.lastMachine()) ?? machines.find(m => m.kind === "local") ?? machines[0];
    });
    const terminalAvailable = () => !phone && (props.terminal !== undefined || store.can(FEATURES.terminal)) && (route().name === "project" || route().name === "task");
    // A section with unsaved changes asks first. Browser Back still goes, and the draft waits in the section for its return.
    const go: Ws["go"] = (to, opts) => {
      if (!opts?.force && route().name === "settings" && settings.leaving(to)) { settings.setPending(to); return; }
      tabRouter.go(to, opts);
    };
    return {
      router: tabRouter, machine, go, terminalAvailable,
      toggleTerminal() { if (terminalAvailable()) panels.toggleTerminal(); },
      inspectable: () => !["sprint", "archive", "settings"].includes(route().name),
      selected: () => local().selected(), select: id => local().select(id),
      reworkIntent: () => local().reworkIntent(),
      dismissRework: () => local().setReworkIntent(null),
      returnForRework(taskId) {
        const view = store.index().byId.get(taskId);
        if (!view || !reworkBinding(view) || !store.can(capabilityOf("rework_task"))) return;
        go({ name: "task", machine: view.machine.id, task: taskId });
        local().setReworkIntent({ taskId });
      },
      codeLeft: () => local().codeLeft(), setCodeLeft: left => local().setCodeLeft(left),
      codeMode: () => local().codeMode(), setCodeMode: mode => local().setCodeMode(mode),
      newItem(kind, project = null, sprint = null) {
        const r = route();
        const here = project ?? (r.name === "project" || r.name === "sprint" ? r.project : null);
        // From a sprint's own pages a new task starts in that sprint; the owner can still pick No sprint.
        const inSprint = sprint ?? (r.name === "sprint" ? r.sprint : r.name === "project" && r.scope.kind === "sprint" ? r.scope.id : null);
        go({ name: "new", machine: machine().id, kind, project: here, ...(inSprint && kind === "task" ? { sprint: inSprint } : {}) });
      },
    };
  };
  const t = (key: CopyKey) => demo?.copy[key] ?? workspaceCopy(key);
  const offline = () => { const s = store.connection().state; return s === "unavailable" || s === "disconnected" || (s === "connecting" && store.ready()); };
  const gate = (type: WorkspaceCommand["type"]) => store.can(capabilityOf(type)) ? undefined : offline() ? OFFLINE_REASON : ["pair_machine", "set_remote_access", "revoke_device"].includes(type) ? "Remote pairing is unavailable until the owner selects a relay server. No connection is attempted." : t("notOffered");
  const branchCopy = createCopy(() => "");
  const ws: Ws = {
    copyText: text => { void branchCopy.copy(text); },
    shell: around, keys: hint => phone ? undefined : hint,
    ...scopedTo(router, () => localOf(tabs.activeId()), store.state),
    notify: props.notify, openResultTarget: props.openResultTarget, unseen, store, panels, theme, buffers, demo, chrome, drafts, localDrafts, terminal: props.terminal, voice: props.voice, settings, t, gate,
    can: store.can,
    needs(type) { const reason = gate(type); return reason ? { "aria-disabled": "true", "data-why": reason } : {}; },
    noOpener: (capability, reason) => store.can(capability) ? undefined : store.connection().state === "connected" ? t(reason) : t("notOffered"),
    externalLabel: () => store.can("workspace.open_editor") && !store.can("workspace.open_vscode") ? "Open in default app" : "Open in VS Code",
    route: value => routeLabel(value, store.state().options, store.state().machines),
    newId: kind => demo?.newId(kind) ?? `${kind}-${unique()}`,
    unique,
    ok(command, then) { void store.dispatch(command).then(receipt => { if (receipt.ok) then(receipt); }); },
    busy: (work, control) => press.track(work, control),
    archiveTask(taskId) {
      const allowed = () => {
        const view = store.index().byId.get(taskId);
        return view && !archiveBlocked(view.task, view.machine) && !gate("archive_task") ? view.task : null;
      };
      const task = allowed();
      if (!task || store.pendingTask("archive_task", taskId)) return;
      const send = async () => !!allowed() && (await store.dispatch({ type: "archive_task", taskId, now: store.clock() })).ok;
      if (task.status === "done") void send();
      else setDialog({
        kind: "confirm", title: "Archive unfinished task?", action: "Archive",
        note: "This task is not finished. Move it to the Archive without checking its result? Work and history are kept.",
        pending: () => store.pendingTask("archive_task", taskId) ? "Archiving task…" : undefined,
        go: send,
      });
    },
    stopTask(taskId) {
      void store.dispatch({ type: "stop_task", taskId, confirmed: demo?.stopConfirmed() ?? true, now: store.clock() });
    },
    closeTask: (id, how, refused) => { closeRefused = refused; setExternalClose(how ?? null); setClosing(id); },
    run: (command: WorkspaceCommand) => store.dispatch(command),
    dialog, open: d => { if (d.kind === "attachment") setAttachment(d); else setDialog(d); }, closeDialog: () => setDialog(null),
    accept(taskId) {
      const task = store.state().tasks.find(t => t.id === taskId), result = task?.result;
      if (!task || !result) return;
      if (acceptNeedsTick(task)) setDialog({ kind: "accept", taskId });
      else void store.dispatch({ type: "accept_result", taskId, digest: result.digest, sourceVersion: result.sourceVersion, now: store.clock() });
    },
    openPalette: () => setPaletteOpen(true),
    openHelp: () => setHelpOpen(true),
    openTaskMenu(taskId, trigger, point) {
      setMenuTask(taskId);
      setMenuSprint(undefined);
      showRowMenu(trigger, point);
    },
    openSprintMenu(sprint, trigger, point) {
      setMenuTask(null);
      setMenuSprint({ id: sprint.id, projectId: sprint.projectId });
      showRowMenu(trigger, point);
    },
  };
  function showRowMenu(trigger: HTMLElement, point?: { x: number; y: number }) {
    if (!taskMenu) return;
    rowTrigger = trigger;
    press.invokedBy(taskMenu, trigger);
    trigger.focus({ preventScroll: true });
    place(taskMenu, trigger, "right");
    if (point) Object.assign(taskMenu.style, { inset: "auto", left: `${point.x}px`, top: `${point.y}px` });
    taskMenu.showPopover?.();
    keepInside(taskMenu);
    taskMenu.scrollTop = 0;
    taskMenu.querySelector<HTMLElement>("[role=menuitem]")?.focus({ preventScroll: true });
  }
  const { machine, go, inspectable, selected, select: setSelected, toggleTerminal } = ws;
  const taskWorkspaceVisible = () => {
    const r = ws.router.route();
    return r.name === "new" && r.kind === "task" && !phone && store.mode === "real"
      && !demo && store.ready() && inspectable() && panels.wide() && panels.inspectorVisible();
  };
  const visibleTaskDock = () => taskWorkspaceVisible() ? taskWorkspaceDock() : undefined;
  const route = () => router.route();

  // A parked tab keeps the state it last showed, and reads the machine again the moment it is on view.
  const paneWs = (id: number, shown: Accessor<boolean>): Ws => {
    const held = <T,>(read: Accessor<T>): Accessor<T> => { let last = untrack(read); return createMemo(() => { if (shown()) last = read(); return last; }); };
    const state = held(store.state), index = held(store.index);
    return { ...ws, ...scopedTo(tabs.routerOf(id), () => localOf(id), state), store: { ...store, state, index } };
  };
  const [recentPanes, setRecentPanes] = createSignal([tabs.activeId()]);
  createEffect(on(tabs.activeId, id => setRecentPanes(held => [id, ...held.filter(v => v !== id).slice(0, RECENT_PANES - 1)])));
  const paneChecks = () => {
    const checks = new Map<number, Set<() => boolean>>();
    return {
      add: (id: number): TabCheck => check => {
        const set = checks.get(id) ?? new Set<() => boolean>();
        checks.set(id, set.add(check));
        return () => { if (set.delete(check) && !set.size) checks.delete(id); };
      },
      any: (id: number) => [...(checks.get(id) ?? [])].some(check => check()),
    };
  };
  const unsent = paneChecks(), retained = paneChecks();
  const mayRelease = (id: number) => canReleasePane(tabs.routerOf(id).route()) && !unsent.any(id) && !retained.any(id);
  const titleOf = (id: number) => {
    const r = tabs.routerOf(id), index = store.index();
    return tabTitle(parseRoute(r.path(), r.search()), {
      project: p => index.summaries.get(p)?.project.name, task: t => index.byId.get(t)?.task.title,
      sprint: s => { const found = store.state().sprints.find(x => x.id === s); return found && sprintView(index, found).title; },
    });
  };
  const closeNow = (id: number) => { tabs.close(id); locals.delete(id); setRecentPanes(held => held.filter(v => v !== id)); };
  const askClose = (id: number) => {
    if (!unsent.any(id)) return closeNow(id);
    setDialog({ kind: "confirm", title: `Close ${titleOf(id)}?`, note: "This tab has text you have not sent yet.", action: "Close tab", danger: true, go: () => { closeNow(id); return true; } });
  };
  let keepStripFocus = false;
  const selectTab = (id: number, keepFocus = false) => { keepStripFocus = keepFocus; tabs.select(id); keepStripFocus = false; };

  createEffect(() => { const r = route(); if ("machine" in r && r.machine && store.state().machines.some(m => m.id === r.machine)) panels.setLastMachine(r.machine); });
  demo?.attach(ws);
  // Keyboard focus never falls out to <body> when a view replaces itself.
  createEffect(on(() => router.path(), () => {
    queueMicrotask(() => { if (document.activeElement === document.body) main?.focus({ preventScroll: true }); });
  }, { defer: true }));
  const modal = () => paletteOpen() || helpOpen();
  createEffect(() => shell?.toggleAttribute("inert", modal()));

  const onKey = (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.isComposing || e.keyCode === 229 || e.getModifierState("AltGraph")) return;
    if (nativeHistoryKey(e) || !store.ready() || document.querySelector("dialog[open]")) return;
    const ctrl = e.ctrlKey || e.metaKey, key = shortcutKey(e);
    const act = (run: () => void) => { e.preventDefault(); run(); };
    if (e.altKey && !ctrl && !e.shiftKey && e.key === "ArrowLeft") return act(() => { if (router.canBack()) router.back(); });
    if (e.altKey && !ctrl && !e.shiftKey && e.key === "ArrowRight") return act(() => { if (router.canForward()) router.forward(); });
    if (ctrl && e.altKey && e.code === "KeyB") return act(() => { if (inspectable()) panels.toggleInspector(); });
    if (ctrl && !e.altKey && !e.shiftKey && key === "b") return act(panels.toggleSidebar);
    if (ctrl && !e.altKey && !e.shiftKey && key === "k") return act(ws.openPalette);
    if (ctrl && !e.altKey && !e.shiftKey && key === "j") return act(toggleTerminal);
    if (ctrl && !e.altKey && !e.shiftKey && key === "n") return act(() => ws.newItem("task"));
    if (ctrl && e.shiftKey && !e.altKey && key === "n") return act(() => ws.newItem("sprint"));
    if (ctrl && !e.altKey && !e.shiftKey && key === "i") return act(() => go({ name: "inbox", machine: machine().id }));
    if (ctrl && !e.altKey && (e.key === "," || (!e.shiftKey && e.code === "Comma"))) return act(() => go({ name: "settings", section: "appearance", machine: null }));
    if (ctrl && !e.altKey && !e.shiftKey && (e.code === "Period" || (!e.code && e.key === "."))) {
      const r = route();
      if (r.name === "task" && sessionModel(store.index(), r.task)?.mode === "live") act(() => ws.stopTask(r.task));
      return;
    }
    if (ctrl || e.altKey || typing(document.activeElement)) return;
    if (e.key === "?") return act(ws.openHelp);
    if (e.key === "/" && route().name === "project") return act(() => {
      const field = document.getElementById("ws-filter");
      if (field) field.focus(); else onScreen().querySelector<HTMLElement>('.pstrip [aria-label="Filter"]')?.click();
    });
    if (e.key === "Escape" && selected()) return act(() => setSelected(null));
    if (e.key === "Escape" && !panels.wide() && panels.overlayOpen()) return act(panels.closeOverlay);
  };
  document.addEventListener("keydown", onKey);
  onCleanup(() => document.removeEventListener("keydown", onKey));
  // Before the terminal and the editor see the key. Ctrl+T and Ctrl+W stay the shell's own while typing there.
  const onTabKey = (e: KeyboardEvent) => {
    if (!store.ready() || e.defaultPrevented || e.isComposing || e.keyCode === 229 || !(e.ctrlKey || e.metaKey) || e.altKey || document.querySelector("dialog[open]")) return;
    const act = (run: () => void) => { e.preventDefault(); e.stopPropagation(); run(); };
    if (e.key === "Tab") return act(() => tabs.cycle(e.shiftKey ? -1 : 1));
    if (e.shiftKey) return;
    const key = shortcutKey(e);
    if (/^[1-9]$/.test(key)) return act(() => tabs.jump(Number(key)));
    if ((document.activeElement as Element | null)?.closest?.(".terminal")) return;
    if (e.code === "KeyT" || e.key === "t") return act(tabs.add);
    if (e.code === "KeyW" || e.key === "w") return act(() => askClose(tabs.activeId()));
  };
  // A phone has no tabs to move between.
  if (!phone) {
    window.addEventListener("keydown", onTabKey, true);
    onCleanup(() => window.removeEventListener("keydown", onTabKey, true));
  }
  // The quiet focus line belongs to keyboard movement alone, so the last way of moving decides it, and any pointer press clears it.
  const keyboard = (on: boolean) => document.documentElement.toggleAttribute("data-keyboard", on);
  const onMoveKey = (e: KeyboardEvent) => { if (e.key === "Tab" || e.key.startsWith("Arrow")) keyboard(true); };
  const onPointer = () => keyboard(false);
  window.addEventListener("keydown", onMoveKey, true);
  window.addEventListener("pointerdown", onPointer, true);
  onCleanup(() => { window.removeEventListener("keydown", onMoveKey, true); window.removeEventListener("pointerdown", onPointer, true); keyboard(false); });
  // A focused control that a projection removes (Request changes once the task reopens) would drop focus to the
  // page body. Focus lands on the main area instead, so the keyboard keeps a place to start from.
  let lastFocus: Element | null = null;
  const onFocusIn = (e: FocusEvent) => { lastFocus = e.target as Element | null; };
  document.addEventListener("focusin", onFocusIn, true);
  const lost = new MutationObserver(() => {
    const active = document.activeElement;
    if ((active && active !== document.body) || !lastFocus || lastFocus.isConnected || document.querySelector("dialog[open]")) return;
    lastFocus = null;
    document.querySelector<HTMLElement>("main[tabindex]")?.focus({ preventScroll: true });
  });
  lost.observe(document.body, { childList: true, subtree: true });
  onCleanup(() => { document.removeEventListener("focusin", onFocusIn, true); lost.disconnect(); });

  createEffect(on(() => router.path(), () => setDrawer(false), { defer: true }));
  createEffect(on(drawer, open => {
    if (open) shell?.querySelector<HTMLElement>(".ws-drawer-h button")?.focus({ preventScroll: true });
    else if (document.activeElement === document.body) shell?.querySelector<HTMLElement>(".ws-phonebar button, .tb-toggle")?.focus({ preventScroll: true });
  }, { defer: true }));
  onCleanup(installSidebarSwipe({
    mode: target => {
      if (!drawerMode() || !shell?.contains(target) || modal() || document.querySelector("dialog[open]")) return null;
      return drawer() ? (target.closest(".ws-drawer-layer") ? "close" : null) : "open";
    },
    commit: mode => setDrawer(mode === "open"),
  }));
  if (phone) {
    // The page is as tall as what the on-screen keyboard leaves, so the composer stays above it. visualViewport is what the
    // WebView reports whether or not it resizes the layout itself; the root takes its height as --ws-vh.
    onCleanup(dropHover());
    const viewport = window.visualViewport;
    const fit = () => document.documentElement.style.setProperty("--ws-vh", `${Math.round(viewport?.height ?? window.innerHeight)}px`);
    fit();
    viewport?.addEventListener("resize", fit);
    window.addEventListener("resize", fit);
    onCleanup(() => { viewport?.removeEventListener("resize", fit); window.removeEventListener("resize", fit); document.documentElement.style.removeProperty("--ws-vh"); });
    phone.attach({ back: phoneBack, openMachineSettings: () => go({ name: "settings", section: "overview", machine: machine().id }) });
    onCleanup(() => phone.attach(null));
  }
  /**
   * Android Back: the top-most menu, dialog or drawer closes first; otherwise the page goes back. False when there was nothing
   * left to close or go back to, so the phone can leave the app.
   */
  function phoneBack(): boolean {
    const openPop = [...document.querySelectorAll<HTMLElement>("[popover]")].reverse().find(p => { try { return p.matches(":popover-open"); } catch { return false; } });
    if (openPop) { openPop.hidePopover?.(); return true; }
    if (paletteOpen()) { setPaletteOpen(false); return true; }
    if (helpOpen()) { setHelpOpen(false); return true; }
    const modal = [...document.querySelectorAll<HTMLDialogElement>("dialog[open]")].at(-1);
    if (modal) {
      // A modal closes the way Escape closes it, so whatever owns it hears that it went.
      if (modal.dispatchEvent(new Event("cancel", { cancelable: true }))) modal.close?.();
      return true;
    }
    if (drawer()) { setDrawer(false); return true; }
    if (panels.overlayOpen()) { panels.closeOverlay(); return true; }
    if (router.canBack()) { router.back(); return true; }
    const r = route();
    if (r.name !== "home" && r.name !== "root") { go({ name: "home", machine: machine().id }); return true; }
    return false;
  }

  // The logo stands only while the machine has not been heard from, or answered without a view to show. A service that cannot be
  // reached is the offline workspace: the frame with its Offline notice and Retry, as on any later disconnect. Once built, the
  // frame stays, so a retry never drops back to the logo.
  const unreachable = () => { const s = store.connection().state; return s === "unavailable" || s === "disconnected"; };
  // The machine's own settings (the composer's models and efforts) are part of the first screen: the logo stays until they are in, or
  // until waiting for them has run out, so the interface is never first shown with its pickers still empty.
  const framed = createMemo<boolean>(was => was || store.loaded() || unreachable(), false);
  const syncing = () => store.ready() && store.syncing();
  const savedOnScreen = () => {
    const r = router.route();
    const projectId = "project" in r ? r.project
      : r.name === "task" ? store.index().byId.get(r.task)?.task.projectId : null;
    return store.state().projects.filter(p => store.savedView(p) && (projectId ? p.id === projectId
      : (r.name === "home" || r.name === "root" || r.name === "board") && p.machineId === ws.machine().id));
  };
  const savedProjectIssue = () => savedOnScreen().some(p => !!p.issue);
  // The frame is built whole, in the same update that ends the logo, so no partial interface is ever painted.
  return <WsContext.Provider value={ws}><Show when={framed()} fallback={<StartupScreen logo={props.logo} notice={props.notice} />}>
    <div class="ws-app" data-shell={phone ? "phone" : undefined} data-drawer={drawerMode() ? (drawer() ? "open" : "closed") : undefined} data-sidebar={panels.sidebarShown() ? "shown" : "hidden"} data-inspector={panels.inspectorHidden() || !inspectable() || !store.ready() ? "hidden" : "shown"}
      data-overlay={panels.overlayOpen() && inspectable() ? "open" : "closed"} data-terminal={panels.terminalOpen() ? "open" : "closed"} style={{ "--sidebar-w": `${panels.sidebarWidth()}px` }}>
      <div class="ws-shell" ref={shell}>
        <Show when={phone} fallback={<TitleBar drawerOpen={drawerMode() ? drawer() : undefined} />}><PhoneBar title={titleOf(tabs.activeId())} drawerOpen={drawer()} openDrawer={() => setDrawer(true)} /></Show>
        <div class="workspace" inert={drawer()}>
          <Show when={!drawerMode()}><Nav /></Show>
          <main class="main" ref={main} tabindex="-1">
            <Show when={!phone || syncing()}>
              <div class="ws-pane-header">
                <Show when={!phone}><TabStrip tabs={tabs} title={titleOf} onSelect={selectTab} onClose={askClose} /></Show>
                <div class="ws-sync-slot">
                  <Show when={syncing()}>
                    <div class="ws-sync" role="status">Updating confirmed state…</div>
                  </Show>
                </div>
              </div>
            </Show>
            <Show when={phone} fallback={<ConnectionNotice />}><PhoneConnection /></Show>
            {/* While the live reads are under way the saved view is shown as it is, with no line: a slow read is no issue.
                Only a genuine failure (offline, a refused or unreadable read) says the live state is unavailable. */}
            <Show when={savedOnScreen().length > 0 && (unreachable() || store.readIssue() || savedProjectIssue())}>
              <div class="strip info" role="status">Saved view; live state unavailable</div>
            </Show>
            <Show when={store.ready() && store.readIssue() && store.connection().state === "connected"}>
              <div class="strip warn" role="alert"><span>Workspace refresh failed. Showing the last loaded view.</span>
                <button class="lnk" onClick={() => void store.reload()}>Retry</button>
              </div>
            </Show>
            <Show when={store.machineIssue() && !store.machineLoaded() && store.connection().state === "connected"}>
              <div class="strip warn" role="alert" data-reason={store.machineIssue() ?? undefined}><span>The machine's models and settings could not be read yet. Retrying automatically.</span>
                <button class="lnk" onClick={() => void store.reload()}>Retry</button>
              </div>
            </Show>
            <Show when={store.modelsIssue() && store.connection().state === "connected"}>
              <div class="strip warn" role="alert" data-reason={store.modelsIssue() ?? undefined}><span>{t(store.modelsIssue() === "failed" ? "modelsFailed" : "modelsSlow")}</span>
                <button class="lnk" onClick={() => void store.reload()}>Retry</button>
              </div>
            </Show>
            <QuestionNotifications tabs={tabs} clicks={props.notificationClicks} service={props.notificationService} />
            {props.notice}
            {/* In a fixed order: moving a mounted pane in the document would lose its scroll positions. */}
            <TaskWorkspaceDock.Provider value={visibleTaskDock}><div class="ws-panes"><For each={[...tabs.ids()].sort((a, b) => a - b)}>{id => {
              const shown = createMemo(() => tabs.activeId() === id);
              return <TabPane id={id} shown={shown} recent={recentPanes} mayRelease={() => mayRelease(id)} make={() => paneWs(id, shown)} unsent={unsent.add(id)} retain={retained.add(id)} keepFocus={() => keepStripFocus} home={() => main} />;
            }}</For></div></TaskWorkspaceDock.Provider>
          </main>
          <Show when={store.ready()}><Inspector taskWorkspaceDock={setTaskWorkspaceDock} taskWorkspaceVisible={taskWorkspaceVisible()} /></Show>
        </div>
        <Show when={drawerMode() && drawer()}>
          <div class="ws-drawer-layer">
            <button class="ws-scrim" aria-label="Close sidebar backdrop" tabindex="-1" onClick={() => setDrawer(false)} />
            <div id="ws-navigation-drawer" class="ws-drawer" role="dialog" aria-modal="true" aria-label="Menu" onKeyDown={e => { if (e.key === "Escape") setDrawer(false); }}>
              <div class="ws-drawer-h"><button class="ib" aria-label="Close menu" onClick={() => setDrawer(false)}><I n="panel-left" /></button><Show when={phone} fallback={<span>Menu</span>}><PhoneDrawerHead onOpen={() => setDrawer(false)} /></Show></div>
              <Nav />
            </div>
          </div>
        </Show>
        <FrameMenus />
        <TaskMenu taskId={menuTask()} focusTrigger={() => rowTrigger?.isConnected && rowTrigger.focus({ preventScroll: true })} sprint={menuSprint() && store.state().sprints.find(s => s.id === menuSprint()!.id && s.projectId === menuSprint()!.projectId)} ref={el => { taskMenu = el; }} />
      </div>
      <Show when={branchCopy.state() !== "idle"}><div class="ws-branch-copy"><CopyFeedback action={branchCopy} trigger={() => document.querySelector<HTMLButtonElement>('[aria-label="Task actions"]') ?? undefined} /></div></Show>
      <ReasonTip />
      <Show when={!phone}><Tooltip /></Show>
      <Palette open={paletteOpen()} onClose={() => setPaletteOpen(false)} />
      <Help open={helpOpen()} onClose={() => setHelpOpen(false)} />
      <Show when={externalClose()} fallback={<CloseDialog taskId={closing()} onClose={() => setClosing(null)} onRefused={message => closeRefused?.(message)} />}>
        <ExternalDoneDialog taskId={closing()} how={externalClose()!} onClose={() => setClosing(null)} />
      </Show>
      <UnsavedOnClose open={closingWindow()} onClose={() => setClosingWindow(false)} />
      <ReviewDialogs />
      <Show when={attachment()} keyed>{d => <AttachmentViewer file={d.file} onClose={() => setAttachment(null)} />}</Show>
      <MachineDialogs />
      <Show when={store.ready()}><SudoPrompts /></Show>
      <Show when={store.ready()}><OwnerActions /></Show>
      <Receipt />
    </div>
  </Show></WsContext.Provider>;
}
export default Workspace;
