// Observe touch without taking ownership of native scrolling or text selection.
const EDGE = 24, INTENT = 12, DISTANCE = 72, FLICK_DISTANCE = 38, FLICK_SPEED = 0.45;
const EDITOR = "input, textarea, select, [contenteditable]:not([contenteditable='false']), [role='textbox'], .cm-editor, .xterm";

function surfaceOwnsSwipe(target: Element, mode: "open" | "close") {
  for (let el: Element | null = target; el; el = el.parentElement) {
    const style = getComputedStyle(el);
    // Surfaces such as the sprint graph reserve horizontal touch for their own pointer handling.
    const action = style.touchAction;
    if (action && !/(^|\s)(auto|manipulation|pan-x|pan-left|pan-right)(\s|$)/.test(action)) return true;
    if (mode !== "open" || el.scrollWidth <= el.clientWidth) continue;
    if (!/^(auto|scroll|overlay)$/.test(style.overflowX || style.overflow)) continue;
    // A rightward finger decreases scrollLeft, including when RTL uses negative offsets.
    if (style.direction === "rtl" ? el.scrollLeft > el.clientWidth - el.scrollWidth : el.scrollLeft > 0) return true;
  }
  return false;
}

export function installSidebarSwipe(options: {
  mode: (target: Element) => "open" | "close" | null;
  commit: (mode: "open" | "close") => void;
}) {
  let start: { id: number; x: number; y: number; at: number; target: Element; mode: "open" | "close" } | undefined;
  const selecting = () => document.getSelection()?.isCollapsed === false;
  const cancel = () => { start = undefined; };
  const begin = (e: TouchEvent) => {
    cancel();
    const t = e.touches[0], target = e.target;
    if (e.touches.length !== 1 || !(target instanceof Element) || selecting() || target.closest(EDITOR)) return;
    if (t.clientX <= EDGE || t.clientX >= window.innerWidth - EDGE) return;
    const mode = options.mode(target);
    if (!mode || surfaceOwnsSwipe(target, mode)) return;
    start = { id: t.identifier, x: t.clientX, y: t.clientY, at: e.timeStamp, target, mode };
  };
  const movement = (t: Touch, from: NonNullable<typeof start>) => ({
    dx: (t.clientX - from.x) * (from.mode === "open" ? 1 : -1),
    dy: Math.abs(t.clientY - from.y),
  });
  const move = (e: TouchEvent) => {
    if (!start) return;
    const t = e.touches[0];
    if (e.touches.length !== 1 || t.identifier !== start.id || selecting()) return cancel();
    const { dx, dy } = movement(t, start);
    if (Math.max(Math.abs(dx), dy) >= INTENT && dx < 1.25 * dy) cancel();
  };
  const end = (e: TouchEvent) => {
    const from = start;
    cancel();
    const t = e.changedTouches[0];
    if (!from || !t || e.touches.length || t.identifier !== from.id || selecting()
      || !from.target.isConnected || options.mode(from.target) !== from.mode) return;
    const { dx, dy } = movement(t, from);
    const elapsed = Math.max(1, e.timeStamp - from.at);
    if (dx >= 1.5 * dy && (dx >= DISTANCE || (dx >= FLICK_DISTANCE && dx / elapsed >= FLICK_SPEED))) options.commit(from.mode);
  };
  const listeners = { touchstart: begin, touchmove: move, touchend: end, touchcancel: cancel };
  const events = Object.keys(listeners) as (keyof typeof listeners)[];
  for (const event of events) document.addEventListener(event, listeners[event], { capture: true, passive: true });
  return () => {
    cancel();
    for (const event of events) document.removeEventListener(event, listeners[event], true);
  };
}
