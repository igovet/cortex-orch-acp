import { createMemo, For, onCleanup, onMount, createEffect } from "solid-js";
import { paintMarkdown, type PaintRun } from "./markdown";

/** Some WebKit hosts omit native undo/redo key bindings. Keep the native history (including for ordinary text inputs). */
export function nativeHistoryKey(e: KeyboardEvent) {
  if (e.defaultPrevented || e.isComposing || e.keyCode === 229 || !(e.ctrlKey || e.metaKey) || e.altKey) return false;
  const key = e.key.toLowerCase();
  const command = key === "z" ? (e.shiftKey ? "redo" : "undo") : key === "y" && !e.shiftKey ? "redo" : null;
  if (!command) return false;
  const el = e.target;
  if (!(el instanceof HTMLTextAreaElement || (el instanceof HTMLInputElement && /^(text|search|email|url|tel|password)$/.test(el.type)))
      || el !== el.ownerDocument.activeElement || el.disabled || el.readOnly || el.closest(".mc-field[data-composing]")) return false;
  if (!el.ownerDocument.execCommand?.(command)) return false;
  e.preventDefault();
  return true;
}

function lineStart(text: string, caret: number) { return text.lastIndexOf("\n", caret - 1) + 1; }
function lineEnd(text: string, caret: number) { const end = text.indexOf("\n", caret); return end < 0 ? text.length : end; }

/** Enter stays an edit, not a send, on both fence markers and the lines between them. */
export function onFenceLine(el: HTMLTextAreaElement) {
  const { value, selectionStart } = el;
  if (!value.includes("```") && !value.includes("~~~")) return false;
  return paintMarkdown(value.slice(0, lineEnd(value, selectionStart))).at(-1)?.cls.split(" ").includes("md-code") ?? false;
}

/** Plan the third backtick on an unfenced line. Pasted Markdown and IME text stay unchanged. */
export function fenceCompletion(el: HTMLTextAreaElement) {
  if (el.disabled || el.readOnly) return;
  const { value, selectionStart: at, selectionEnd } = el;
  if (at < 2 || at !== selectionEnd) return;
  const start = lineStart(value, at);
  const opener = /^([ \t]*)``$/.exec(value.slice(start, at));
  if (!opener || value.slice(at, lineEnd(value, at)).trim()) return;
  // The preview and the editor agree about what is inside a fence.
  if (paintMarkdown(value.slice(0, start) + "code").at(-1)?.cls.includes("md-code-body")) return;
  const insert = "`\n\n" + opener[1] + "```";
  return () => {
    if (!el.isConnected || el.disabled || el.value !== value || el.selectionStart !== at || el.selectionEnd !== at) return false;
    // A native editor transaction keeps the generated pair in the undo history.
    const doc = el.ownerDocument;
    if (doc.activeElement === el) doc.execCommand?.("insertText", false, insert);
    const fallback = el.value === value;
    if (fallback) el.setRangeText(insert, at, at, "end");
    el.setSelectionRange(at + 2, at + 2);
    if (fallback) el.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: insert }));
    return true;
  };
}

/** One drawn line: its classes (block, box and box edge) and its runs. Equal lines keep their object, so their DOM stays. */
type Line = { cls: string; runs: PaintRun[] };

/** What the layer must share with the field so that every character lands where the field puts it. */
const SHARED = ["font-family", "font-size", "font-weight", "font-style", "font-stretch", "font-variant", "font-feature-settings", "font-variation-settings",
  "font-kerning", "font-optical-sizing", "font-synthesis", "line-height", "letter-spacing", "word-spacing", "text-transform", "text-indent", "tab-size",
  "text-rendering", "white-space", "overflow-wrap", "word-break", "line-break", "hyphens", "direction", "unicode-bidi", "box-sizing",
  "padding-top", "padding-bottom", "padding-left", "border-top-width", "border-right-width", "border-bottom-width", "border-left-width"];

function lines(text: string, previous: Line[]): Line[] {
  const painted = paintMarkdown(text);
  const next = painted.map((l, i): Line => {
    const box = l.box ? ` md-box md-box-${l.box.split(":")[0]}${painted[i - 1]?.box !== l.box ? " md-first" : ""}${painted[i + 1]?.box !== l.box ? " md-last" : ""}` : "";
    return { cls: `md-l${l.cls ? ` ${l.cls}` : ""}${box}`, runs: l.runs };
  });
  const pool = new Map<string, Line[]>();
  for (const l of previous) { const key = JSON.stringify(l), list = pool.get(key); if (list) list.push(l); else pool.set(key, [l]); }
  return next.map(l => pool.get(JSON.stringify(l))?.shift() ?? l);
}

/**
 * The unfocused draft's Markdown preview, hidden from assistive technology and the pointer. During editing the
 * native textarea paints its own text and caret. The preview follows its font, padding, width and scroll.
 */
export function MarkdownMirror(props: { text: string; field: () => HTMLTextAreaElement | undefined }) {
  let layer!: HTMLDivElement;
  const shown = createMemo<Line[]>(previous => lines(props.text, previous), []);
  const sync = () => {
    const el = props.field();
    if (!el || !layer || typeof getComputedStyle !== "function") return;
    const style = getComputedStyle(el);
    for (const name of SHARED) { const value = style.getPropertyValue(name); if (value) layer.style.setProperty(name, value); }
    // A scrollbar in the field narrows its text; the layer leaves the same room on the right.
    const borders = (parseFloat(style.borderLeftWidth) || 0) + (parseFloat(style.borderRightWidth) || 0);
    const bar = Math.max(0, el.offsetWidth - el.clientWidth - borders);
    layer.style.paddingRight = `${(parseFloat(style.paddingRight) || 0) + bar}px`;
    layer.scrollTop = el.scrollTop;
  };
  // After the field has taken the value and fitted its height, so the scrollbar and scroll position are the new ones.
  createEffect(() => { shown(); queueMicrotask(sync); });
  onMount(() => {
    const el = props.field();
    if (!el) return;
    sync();
    const follow = () => { layer.scrollTop = el.scrollTop; };
    el.addEventListener("scroll", follow, { passive: true });
    onCleanup(() => el.removeEventListener("scroll", follow));
    if (typeof ResizeObserver === "undefined") return;
    const box = new ResizeObserver(() => sync());
    box.observe(el);
    onCleanup(() => box.disconnect());
  });
  return <div ref={layer} class="mc-mirror" aria-hidden="true">
    <For each={shown()}>{l => <div class={l.cls}>{l.runs.length ? l.runs.map(r => r.cls ? <span class={r.cls}>{r.text}</span> : r.text) : <br />}</div>}</For>
  </div>;
}
