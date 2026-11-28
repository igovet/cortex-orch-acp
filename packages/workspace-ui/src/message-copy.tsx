import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { I } from "./kit";

/** Use the clipboard event while the originating press still has user activation. This path does not change the selection. */
function copyDuringPress(text: string): boolean {
  if (typeof document === "undefined" || typeof document.execCommand !== "function") return false;
  let supplied = false;
  const supply = (event: ClipboardEvent) => {
    if (!event.cancelable) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (!event.clipboardData) return;
    event.clipboardData.setData("text/plain", text);
    supplied = true;
  };
  document.addEventListener("copy", supply, true);
  try { return document.execCommand("copy") && supplied; }
  catch { return false; }
  finally { document.removeEventListener("copy", supply, true); }
}

/** Text handed to the clipboard as it is, or false when the clipboard refused it or is not there at all. */
export async function writeClipboard(text: string): Promise<boolean> {
  if (copyDuringPress(text)) return true;
  try {
    const clipboard = globalThis.navigator?.clipboard;
    if (!clipboard?.writeText) return false;
    await clipboard.writeText(text);
    return true;
  } catch { return false; }
}

const SHOWN_MS = 1600;

/** One press of a copy control: "Copied" only after the clipboard took the text, then quiet again after a short while. */
export function createCopy(text: () => string | null | undefined) {
  const [state, setState] = createSignal<"idle" | "copied" | "failed">("idle");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let generation = 0;
  onCleanup(() => { generation++; clearTimeout(timer); });
  const [manual, setManual] = createSignal<string | null>(null);
  const dismiss = () => { setState("idle"); setManual(null); };
  const copy = async (value = text() ?? "") => {
    const run = ++generation;
    clearTimeout(timer);
    dismiss();
    const ok = await writeClipboard(value);
    if (run !== generation) return;
    setState(ok ? "copied" : "failed");
    if (!ok) { setManual(value); return; }
    timer = setTimeout(() => { if (run === generation) setState("idle"); }, SHOWN_MS);
  };
  return { state, copy, manual, dismiss };
}

/** Announced politely, not a status role: the timeline's one status line stays what the task is doing. */
const CopyNote = (props: { state: "idle" | "copied" | "failed" }) => <span class="ws-copy-note" aria-live="polite">
  <Show when={props.state === "copied"}><span class="st-ok">Copied</span></Show>
  <Show when={props.state === "failed"}><span class="st-bad">Not copied</span></Show>
</span>;

/** WebKit's native click default can collapse a selection after focus returns to the window. */
export function selectManualField(field: HTMLInputElement | HTMLTextAreaElement) {
  field.focus({ preventScroll: true });
  field.select();
  requestAnimationFrame(() => { if (document.activeElement === field) field.select(); });
}

function ManualCopy(props: { value: string; dismiss: () => void; trigger: () => HTMLElement | undefined }) {
  let field!: HTMLTextAreaElement;
  const close = () => { props.dismiss(); props.trigger()?.focus({ preventScroll: true }); };
  onMount(() => { field.focus({ preventScroll: true }); field.select(); });
  return <span class="ws-object-id-manual">
    <label>Copy the selected text manually<textarea class="inp mono" ref={field} readonly value={props.value}
      onMouseDown={e => { if (e.button === 0) { e.preventDefault(); selectManualField(field); } }} onClick={() => selectManualField(field)} onKeyDown={e => { if (e.key === "Escape") { e.stopPropagation(); close(); } }} /></label>
    <button type="button" class="btn btn-sm" onClick={close}>Close</button>
  </span>;
}

export function CopyFeedback(props: { action: ReturnType<typeof createCopy>; trigger: () => HTMLElement | undefined; sensitive?: boolean }) {
  return <><CopyNote state={props.action.state()} /><Show when={props.action.manual() !== null}>{_ => {
    const [revealed, setRevealed] = createSignal(false);
    return <Show when={!props.sensitive || revealed()} fallback={<button type="button" class="lnk" onClick={() => setRevealed(true)}>Select link manually</button>}>
      <ManualCopy value={props.action.manual()!} dismiss={props.action.dismiss} trigger={props.trigger} />
    </Show>;
  }}</Show></>;
}

export function CopyButton(props: { text: () => string; label: string; ariaLabel?: string; class: string; iconSize?: 12 | 14; sensitive?: boolean }) {
  let button: HTMLButtonElement | undefined;
  const action = createCopy(props.text);
  return <><button ref={button} type="button" class={props.class} aria-label={props.ariaLabel} onClick={() => void action.copy()}>
    <Show when={props.iconSize}><I n={action.state() === "copied" ? "check" : "copy"} s={props.iconSize} /></Show>{props.label}
  </button><CopyFeedback action={action} trigger={() => button} sensitive={props.sensitive} /></>;
}

/**
 * Copies a message's Markdown source exactly as it was recorded, never what the screen made of it: a view that clips or
 * folds the message still copies the whole of it. "Copied" is said only after the clipboard took the text.
 */
export function CopySource(props: { text: string | null | undefined; label?: string }) {
  let button: HTMLButtonElement | undefined;
  const { state, copy, manual, dismiss } = createCopy(() => props.text);
  const label = () => props.label ?? "Copy message as Markdown";
  return <span class="ws-copy-src">
    <button ref={button} type="button" class="ws-copy-btn" aria-label={label()} onClick={() => void copy()}>
      <I n={state() === "copied" ? "check" : "copy"} s={12} /><span>Copy</span>
    </button>
    <CopyNote state={state()} />
    <Show when={manual() !== null}><ManualCopy value={manual()!} dismiss={dismiss} trigger={() => button} /></Show>
  </span>;
}

/** A code block's own copy control: it copies the block's lines as written, without the fences around them. */
export function CopyCode(props: { text: string; lang?: string }) {
  let button: HTMLButtonElement | undefined;
  const { state, copy, manual, dismiss } = createCopy(() => props.text);
  return <span class="ws-code-tools">
    <CopyNote state={state()} />
    <Show when={manual() !== null}><ManualCopy value={manual()!} dismiss={dismiss} trigger={() => button} /></Show>
    <button ref={button} type="button" class="ws-code-copy" aria-label={props.lang ? `Copy ${props.lang} code` : "Copy code"} onClick={() => void copy()}>
      <I n={state() === "copied" ? "check" : "copy"} s={12} /><span>Copy</span>
    </button>
  </span>;
}

/** The row under a message that holds its copy control, on the side the message sits. */
export function MessageTools(props: { text: string | null | undefined; end?: boolean; label?: string }) {
  return <div class={`ws-msg-tools${props.end ? " end" : ""}`}><CopySource text={props.text} label={props.label} /></div>;
}
