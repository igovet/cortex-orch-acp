import { createSignal, onCleanup, onMount, Show } from "solid-js";
import type { Attachment } from "@cortex/workspace-domain";
import { attachmentPreview, attachmentText } from "./attachments";
import { useWs } from "./ctx";
import { I, placeFocus } from "./kit";

const fit = { scale: 1, x: 0, y: 0 };
const clamp = (n: number, limit: number) => Math.min(limit, Math.max(-limit, n));

/** A viewport overlay. The native top layer keeps the underlying form intact and out of the focus order. */
export function AttachmentViewer(props: { file: Attachment; onClose: () => void }) {
  const ws = useWs();
  const source = attachmentPreview(props.file);
  // A text file reads as its text; its first 20,000 characters are shown and the rest stays in the file.
  const text = source ? null : attachmentText(props.file);
  const [view, setView] = createSignal(fit);
  const [broken, setBroken] = createSignal(false), [dragging, setDragging] = createSignal(false);
  const [saved, setSaved] = createSignal(""), [failure, setFailure] = createSignal(""), [saving, setSaving] = createSignal(false);
  let overlay!: HTMLDialogElement, stage!: HTMLDivElement, close!: HTMLButtonElement;
  let image: HTMLImageElement | undefined;
  let drag: { id: number; x: number; y: number } | undefined;
  const preview = () => !!source && !broken();
  const move = (scale: number, x: number, y: number) => {
    if (!image || scale === 1) { setView(fit); return; }
    const xLimit = Math.max(0, (image.clientWidth * scale - stage.clientWidth) / 2);
    const yLimit = Math.max(0, (image.clientHeight * scale - stage.clientHeight) / 2);
    setView({ scale, x: clamp(x, xLimit), y: clamp(y, yLimit) });
  };
  const zoom = (factor: number, atX = 0, atY = 0) => {
    const { scale, x, y } = view();
    const next = Math.min(8, Math.max(1, scale * factor));
    const ratio = next / scale;
    move(next, atX + (x - atX) * ratio, atY + (y - atY) * ratio);
  };
  const wheel = (e: WheelEvent) => {
    if (!preview() || !e.deltaY) return;
    e.preventDefault();
    const rect = stage.getBoundingClientRect();
    const pixels = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? stage.clientHeight : 1);
    zoom(Math.exp(clamp(-pixels * 0.0025, 1)), e.clientX - rect.left - rect.width / 2, e.clientY - rect.top - rect.height / 2);
  };
  const save = async () => {
    if (saving()) return;
    setSaving(true); setSaved(""); setFailure("");
    try { const where = await ws.store.saveAttachment(props.file); if (where.path) setSaved(`Saved to ${where.path}.`); }
    catch (e) { setFailure(e instanceof Error ? e.message : "The file could not be saved."); }
    finally { setSaving(false); }
  };
  onMount(() => {
    const opener = document.activeElement;
    if (typeof overlay.showModal === "function") overlay.showModal(); else overlay.setAttribute("open", "");
    placeFocus(close);
    stage.addEventListener("wheel", wheel, { passive: false });
    const resize = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(() => {
      const { scale, x, y } = view(); move(scale, x, y);
    });
    resize?.observe(stage);
    if (image) resize?.observe(image);
    onCleanup(() => {
      stage.removeEventListener("wheel", wheel);
      resize?.disconnect();
      if (overlay.open && typeof overlay.close === "function") overlay.close(); else overlay.removeAttribute("open");
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus({ preventScroll: true });
    });
  });
  const endDrag = (e: PointerEvent) => { if (drag?.id === e.pointerId) { drag = undefined; setDragging(false); } };
  const key = (e: KeyboardEvent) => {
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); props.onClose(); return; }
    if (!preview() || e.altKey || e.ctrlKey || e.metaKey) return;
    const { scale, x, y } = view();
    switch (e.key) {
      case "+": case "=": zoom(1.25); break;
      case "-": zoom(0.8); break;
      case "0": setView(fit); break;
      case "ArrowLeft": move(scale, x + 48, y); break;
      case "ArrowRight": move(scale, x - 48, y); break;
      case "ArrowUp": move(scale, x, y + 48); break;
      case "ArrowDown": move(scale, x, y - 48); break;
      default: return;
    }
    e.preventDefault();
  };
  return <dialog ref={overlay} class="ws-attachment-overlay" aria-label={`Attachment: ${props.file.name}`}
    on:keydown={key} onCancel={e => { e.preventDefault(); props.onClose(); }}>
    <div ref={stage} class="ws-attachment-stage" data-zoomed={view().scale > 1 ? "" : undefined} data-dragging={dragging() ? "" : undefined}
      on:pointerdown={e => {
        if (!preview() || view().scale <= 1 || drag || e.button !== 0) return;
        drag = { id: e.pointerId, x: e.clientX, y: e.clientY }; setDragging(true);
        stage.setPointerCapture?.(e.pointerId);
      }}
      on:pointermove={e => {
        if (!drag || drag.id !== e.pointerId) return;
        const { scale, x, y } = view();
        move(scale, x + e.clientX - drag.x, y + e.clientY - drag.y);
        drag = { id: e.pointerId, x: e.clientX, y: e.clientY };
      }}
      on:pointerup={endDrag} on:pointercancel={endDrag} on:lostpointercapture={endDrag}>
      <Show when={preview()} fallback={text
        ? <div class="ws-attachment-empty"><strong>{props.file.name}</strong>
          <pre class="ws-attachment-text" tabIndex={0} aria-label={`Text of ${props.file.name}`}>{text.text}</pre>
          <Show when={text.truncated}><p class="ws-attachment-note">Showing the first 20,000 characters. The whole file is sent.</p></Show>
        </div>
        : <div class="ws-attachment-empty"><strong>{props.file.name}</strong>
          <p role={broken() ? "alert" : undefined}>{broken() ? "This image could not be displayed." : "There is no preview for this kind of file."}</p>
        </div>
      }>
        <img ref={image} class="ws-att-big" src={source!} alt={props.file.name} draggable={false}
          style={{ transform: `translate(${view().x}px, ${view().y}px) scale(${view().scale})` }}
          onError={() => { setBroken(true); setView(fit); }} />
      </Show>
    </div>
    <button ref={close} type="button" class="ib ws-attachment-close" aria-label="Close attachment" onClick={props.onClose}><I n="x" /></button>
    <div class="ws-attachment-controls">
      <Show when={preview()}>
        <button type="button" class="ib" aria-label="Zoom out" onClick={() => zoom(0.8)}><I n="minus" /></button>
        <button type="button" class="btn" aria-label="Reset zoom" onClick={() => setView(fit)}>{Math.round(view().scale * 100)}%</button>
        <button type="button" class="ib" aria-label="Zoom in" onClick={() => zoom(1.25)}><I n="plus" /></button>
      </Show>
      <Show when={ws.store.canSaveAttachment()}><button type="button" class="btn" disabled={saving()} onClick={() => void save()}>Save a copy</button></Show>
      <Show when={saved()}><span class="cap" role="status">{saved()}</span></Show>
      <Show when={failure()}><span class="cap st-warn" role="alert">{failure()}</span></Show>
    </div>
  </dialog>;
}
