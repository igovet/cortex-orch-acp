import { createEffect, onCleanup } from "solid-js";

/** Keeps a textarea as tall as its text, from the height its stylesheet gives it up to the `textarea[data-grow]` max-height, and scrolling only past that. Measured, because WebKitGTK has no `field-sizing: content`. */
export function autoGrow(el: HTMLTextAreaElement, value: () => string) {
  el.dataset.grow = "";
  let width = 0, height = 0, pending = 0;
  const cap = () => { const max = parseFloat(getComputedStyle(el).maxHeight); return Number.isFinite(max) ? max : Infinity; };
  const fit = () => {
    // A field that is not laid out reads 0. It keeps its height, and the observer fits it once it shows.
    if (!el.getClientRects().length) { width = 0; return; }
    // A field already at its cap whose text still overflows stays as it is: folding it to measure would lay the whole (possibly very
    // long) text out a second time on every key, and its scrollbar and caret would flash.
    if (height && height >= cap() - 1 && el.offsetWidth === width && el.offsetHeight === height && el.scrollHeight > el.clientHeight) return;
    // Measuring folds the field for a moment, which can pull a scrolled page back: each scrolled box around it is put back where it was.
    // Nothing around the field is held to its height, because a held grid, like a dialog's .fld, stretches the field it measures.
    const kept: [Element, number][] = [];
    for (let box = el.parentElement; box; box = box.parentElement) if (box.scrollTop) kept.push([box, box.scrollTop]);
    // Measured without a scrollbar, whose width could wrap one more line than the field will show.
    el.style.overflowY = "hidden";
    el.style.height = "";
    const needed = el.scrollHeight + el.offsetHeight - el.clientHeight;
    el.style.height = `${needed}px`;
    for (const [box, top] of kept) box.scrollTop = top;
    width = el.offsetWidth; height = el.offsetHeight;
    el.style.overflowY = height < needed ? "auto" : "hidden";
  };
  // Every change of the value, typed or not. It runs after the value reaches the field.
  createEffect(() => { value(); fit(); });
  if (typeof ResizeObserver === "undefined") return;
  // Anything but this field's own fit: shown again, a new width, or a window whose height moved the cap. A frame later, so the fit is not a second change inside this observation.
  const box = new ResizeObserver(() => {
    if (el.offsetWidth === width && el.offsetHeight === height) return;
    cancelAnimationFrame(pending);
    pending = requestAnimationFrame(fit);
  });
  box.observe(el);
  onCleanup(() => { box.disconnect(); cancelAnimationFrame(pending); });
}
