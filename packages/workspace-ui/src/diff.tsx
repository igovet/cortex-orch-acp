import { createMemo, createSignal, For, Show } from "solid-js";
import type { AttachmentInput, DiffHunk, DiffLine, FileDiff, ReviewComment } from "@cortex/workspace-domain";
import { AttachChips, createAttachments, createDictation, MessageComposer } from "./composer";
import { useWs } from "./ctx";
import { createUnsent } from "./freshness";
import { highlight } from "./highlight";
import { Keyed } from "./kit";
import { ResultText } from "./result-text";
import { partialDiff, splitRows, withoutSpace } from "./review-model";

export const Code = (props: { path: string; text: string }) =>
  <For each={highlight(props.path, props.text)}>{t => t.c ? <span class={t.c}>{t.t}</span> : t.t}</For>;

export const Counts = (props: { add: number; del: number }) => <span class="tnum"><Show when={props.add > 0 || props.del === 0}><span class="add">+{props.add}</span></Show>{props.add > 0 && props.del > 0 ? " " : ""}<Show when={props.del > 0}><span class="del">−{props.del}</span></Show></span>;
export const STATUS_WORD: Record<string, string> = { M: "Modified", A: "Added", D: "Deleted", U: "Untracked", C: "Conflict" };
export const GitLetter = (props: { status: string }) => <span data-tooltip={STATUS_WORD[props.status]} class={`gs gs-${props.status.toLowerCase()}`}><span aria-hidden={STATUS_WORD[props.status] ? "true" : undefined}>{props.status}</span><span class="ws-sr">{STATUS_WORD[props.status]}</span></span>;

/** `draft` and `onDraft` keep what is being written outside the form, so a line redrawn by a background read gives it back. */
function CommentForm(props: { value: string; files?: AttachmentInput[]; draft?: string; onDraft?: (text: string) => void; onSave: (text: string, attachments: AttachmentInput[]) => void; onCancel: () => void }) {
  const [text, setTextNow] = createSignal(props.draft ?? props.value);
  const setText = (value: string) => { setTextNow(value); props.onDraft?.(value); };
  const files = createAttachments(), mic = createDictation();
  files.set(props.files ?? []);
  createUnsent(() => text().trim() !== props.value.trim());
  const save = () => {
    if (!text().trim() || files.busy()) return;
    const prepared = files.prepare(text());
    if (prepared) props.onSave(prepared.text, prepared.attachments);
  };
  // A saved comment calls no model, so it has no model or effort choice.
  return <div class="cmt cmt-edit"><MessageComposer class="mc-inline" label="Comment" placeholder="Write a comment…" text={text()} onText={setText} files={files} mic={mic} autofocus onEscape={() => props.onCancel()}
    extra={<button type="button" class="btn" onClick={() => props.onCancel()}>Cancel</button>}
    send={{ label: "Save comment", why: files.busy() ? "Attachments are still loading" : text().trim() ? undefined : "Write a comment first", go: save }} /></div>;
}

function Comment(props: { taskId: string; c: ReviewComment }) {
  const ws = useWs();
  const [editing, setEditing] = createSignal(false);
  return <Show when={editing()} fallback={<div class="cmt"><div class="cmt-b"><ResultText breaks text={props.c.text} /><AttachChips files={props.c.attachments} open /></div>
    <div class="cmt-f">{props.c.sent ? "Sent" : "Your draft comment"} on line {props.c.line}<span class="grow"></span>
      <Show when={!props.c.sent}><button class="btn btn-sm" onClick={() => setEditing(true)}>Edit</button><button class="btn btn-sm" {...ws.needs("remove_comment")} onClick={() => ws.run({ type: "remove_comment", taskId: props.taskId, commentId: props.c.id })}>Delete</button></Show></div></div>}>
    <CommentForm value={props.c.text} files={props.c.attachments} onCancel={() => setEditing(false)} onSave={(text, attachments) => { ws.ok({ type: "edit_comment", taskId: props.taskId, commentId: props.c.id, text, attachments }, () => { setEditing(false); }); }} />
  </Show>;
}

export type HunkActions = { reason?: string; stage: (hunk: number) => void; revert: (hunk: number) => void; staged: (hunk: number) => boolean };
const lineOf = (l: DiffLine) => l.new ?? l.old!;

/** One file's diff. A line takes a comment from the plus beside its number; comments gather into one message. */
export function Diff(props: { file: FileDiff; layout: "unified" | "split"; hideSpace?: boolean; actions?: HunkActions; taskId?: string; comments?: ReviewComment[] }) {
  const ws = useWs();
  const [adding, setAdding] = createSignal<number | null>(null);
  // The new comment being written, by line: a line rebuilt when a background read changes this file keeps its words.
  const drafts = new Map<number, string>();
  const hunks = createMemo(() => props.hideSpace ? props.file.hunks.map(withoutSpace) : props.file.hunks);
  const at = (line: number) => (props.comments ?? []).filter(c => c.line === line);
  const head = (h: DiffHunk, i: number) => <div class="dl hunk"><span>{h.header}</span>
    <Show when={props.actions}>{a => <span class="hact">
      <button class="btn btn-sm" aria-disabled={a().reason ? "true" : undefined} data-why={a().reason} aria-pressed={a().staged(i)} onClick={() => { if (!a().reason) a().stage(i); }}>{a().staged(i) ? "Unstage hunk" : "Stage hunk"}</button>
      <button class="btn btn-sm" aria-disabled={a().reason ? "true" : undefined} data-why={a().reason} onClick={() => { if (!a().reason) a().revert(i); }}>Revert hunk</button></span>}</Show></div>;
  const save = (text: string, attachments: AttachmentInput[], line: number) => { if (props.taskId) ws.ok({ type: "add_comment", taskId: props.taskId, path: props.file.path, line, text, attachments }, () => { drafts.delete(line); setAdding(null); }); };
  const below = (l: DiffLine) => <Show when={props.taskId}>
    <Keyed each={at(lineOf(l))} by={c => c.id}>{c => <Comment taskId={props.taskId!} c={c()} />}</Keyed>
    <Show when={adding() === lineOf(l)}><CommentForm value="" draft={drafts.get(lineOf(l))} onDraft={text => drafts.set(lineOf(l), text)} onCancel={() => { drafts.delete(lineOf(l)); setAdding(null); }} onSave={(text, attachments) => save(text, attachments, lineOf(l))} /></Show>
  </Show>;
  const mark = (l: DiffLine) => l.kind === "add" ? "+" : l.kind === "del" ? "−" : "";
  return <>
    <Show when={props.file.hunks.length > 0} fallback={<div class="cap muted ws-pad">{ws.t("noDiff")}</div>}>
      <Show when={props.layout === "unified"} fallback={<div class="sbs">
        <For each={[0, 1]}>{side => <div class="side"><For each={hunks()}>{h => <>
          <div class="sl gap"><span class="n"></span><span class="m"></span><span class="c faint">{side === 0 ? h.header : ""}</span></div>
          <For each={splitRows(h)}>{row => {
            const line = () => side === 0 ? row.left : row.right;
            return <Show when={line()} fallback={<div class="sl gap"><span class="n"></span><span class="m"></span><span class="c"></span></div>}>{l =>
              <div class={`sl${l().kind === "ctx" ? "" : ` ${l().kind}`}`}><span class="n">{side === 0 ? l().old : l().new}</span><span class="m">{mark(l())}</span><span class="c"><Code path={props.file.path} text={l().text} /></span></div>}</Show>;
          }}</For>
        </>}</For></div>}</For>
      </div>}>
        <div class="code"><For each={hunks()}>{(h, i) => <>
          {head(h, i())}
          <For each={h.lines}>{l => <>
            <div class={`dl${l.kind === "ctx" ? "" : ` ${l.kind}`}`}><span class="n">{l.old}</span><span class="n">{l.new}</span>
              <span class="m ws-m">{mark(l)}<Show when={props.taskId}><button class="ws-plus" aria-label={`Comment on line ${lineOf(l)}`} onClick={() => setAdding(lineOf(l))}>+</button></Show></span>
              <span class="c"><Code path={props.file.path} text={l.text} /></span></div>
            {below(l)}
          </>}</For>
        </>}</For></div>
      </Show>
    </Show>
    <Show when={partialDiff(props.file) && props.file.hunks.length > 0}><div class="cap faint ws-pad">{ws.t("partialDiff")}</div></Show>
  </>;
}
