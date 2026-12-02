import { createMemo, createSignal, onCleanup, Show } from "solid-js";
import { FEATURES, taskEditable } from "@cortex/workspace-domain";
import { createAttachments, createDictation, MessageComposer, RouteBar } from "./composer";
import { useWs } from "./ctx";
import { I } from "./kit";
import { ActionBar } from "./layout";

export function InitialTaskTitle(props: { value: string; onInput: (title: string) => void; disabled: boolean }) {
  return <label class="fld">
    <span class="lab">Task title (optional)</span>
    <input class="inp" aria-label="Task title (optional)" maxLength={200} value={props.value} disabled={props.disabled}
      placeholder="Leave blank to generate a title" onInput={e => props.onInput(e.currentTarget.value)} />
  </label>;
}

/** A frozen version protects the owner's draft from a background update or a competing Start. */
export function EditTask(props: { taskId: string; onClose: () => void }) {
  const ws = useWs();
  const current = createMemo(() => ws.store.index().byId.get(props.taskId));
  const initial = current()!.task;
  const version = initial.sourceVersion;
  const [title, setTitle] = createSignal(initial.title);
  const [text, setText] = createSignal(initial.description);
  const [settings, setSettings] = createSignal({...initial.settings});
  const [checkout, setCheckout] = createSignal(initial.checkout.kind);
  const [loaded, setLoaded] = createSignal(false), [failed, setFailed] = createSignal(false);
  const [saving, setSaving] = createSignal(false), [error, setError] = createSignal("");
  const files = createAttachments(), mic = createDictation();
  let alive = true;
  onCleanup(() => { alive = false; });
  const needsDescription = initial.descriptionPreview !== undefined;
  const load = () => {
    setFailed(false);
    const description = needsDescription
      ? ws.store.readTaskDescription(initial.projectId, props.taskId, version)
      : Promise.resolve(initial.description);
    Promise.all([description, ws.store.readTaskAttachments(props.taskId)]).then(
      ([savedText, list]) => { if (alive) { setText(savedText); files.set(list); setLoaded(true); } },
      () => { if (alive) setFailed(true); });
  };
  load();
  const off = () => !current() || !taskEditable(current()!.task) ? "This task has started or closed and can no longer be edited."
    : current()!.machine.connection !== "connected" ? "The machine is offline. Your draft stays here."
    : current()!.task.sourceVersion !== version ? "This draft changed. Reopen it before editing."
    : !loaded() ? (needsDescription ? "Read the saved description and attachments before editing." : "Read the saved attachments before editing.")
    : saving() ? "Saving…" : undefined;
  const worktreeOff = () => current()?.project.hasGit === false ? ws.t("worktreeNeedsGit")
    : !ws.can(FEATURES.taskWorktrees) ? ws.t("noTaskWorktrees") : undefined;
  const why = () => off() ?? (checkout() === "worktree" ? worktreeOff() : undefined) ?? (!version && ws.store.mode === "real" ? "Refresh this task before editing." : !title().trim() || !text().trim() ? "Write a title and description first." : undefined);
  const save = async () => {
    if (why() || files.busy()) return;
    const prepared = files.prepare(text());
    if (!prepared) return;
    setSaving(true); setError("");
    try {
      const receipt = await ws.run({type:"edit_task",taskId:props.taskId,expectedVersion:version ?? "1",
        title:title(),description:prepared.text,attachments:prepared.attachments,settings:settings(),checkout:{kind:checkout()}});
      if (receipt.ok) props.onClose(); else setError(receipt.message);
    } finally { setSaving(false); }
  };
  return <>
    <div class="dlg-h"><h2>Edit task</h2><button data-tooltip="" class="ib" aria-label="Cancel editing" onClick={props.onClose}><I n="x" /></button></div>
    <div class="dlg-b">
      <label class="fld"><span class="lab">Title</span><input class="inp" aria-label="Task title" maxLength={200} value={title()} disabled={!!off()} onInput={e => setTitle(e.currentTarget.value)} /></label>
      <Show when={failed()}><div role="alert">{needsDescription ? "The saved description or attachments could not be read." : "Saved attachments could not be read."} Nothing was replaced. <button class="btn btn-sm" onClick={load}>Retry</button></div></Show>
      <MessageComposer label="Task description" placeholder="Describe the task. Tag @files or use /skills." text={text()} onText={setText} files={files} mic={mic} off={off()}
        suggest={current() ? { projectId: current()!.task.projectId, taskId: props.taskId, skills: true } : undefined}
        effect="Saves this task only. It does not start work or change its dependencies."
        route={<RouteBar id="edit-task" disabled={off()} settings={settings()} onChange={patch => setSettings({...settings(),...patch})} />}
        sendKey="mod-enter" send={{label:"Save changes",needs:"edit_task",why:why(),go:() => { void save(); }}} />
        <label class="fld"><span class="lab">Checkout</span><select class="inp" aria-label="Task checkout" aria-describedby={worktreeOff() ? "edit-worktree-reason" : undefined} disabled={!!off()} value={checkout()} onChange={e => setCheckout(e.currentTarget.value as "main" | "worktree")}>
          <option value="main">Project folder</option><option value="worktree" disabled={!!worktreeOff()}>Separate worktree</option>
        </select></label>
        <Show when={worktreeOff()}>{reason => <div id="edit-worktree-reason" class="cap muted">{reason()}</div>}</Show>
      <Show when={error()}><div class="err" role="alert">{error()} Your changes stay here. For a stale edit, copy your changes, then close and reopen the editor to review the current task before reapplying them.</div></Show>
    </div>
    <ActionBar place="dialog"><button class="btn btn-line" onClick={props.onClose}>Cancel</button></ActionBar>
  </>;
}
