type EditCode = "KeyA" | "KeyC" | "KeyV" | "KeyX";

/** GTK cannot bind the editing keys when its keymap has no corresponding Latin group.
 * Ask the shell to use WebKit's editing command. The shell still requires a matching
 * native key press; this event alone is never clipboard authority. */
export function nativeEditKey(event: KeyboardEvent, run: (code: EditCode) => void) {
  if (!event.isTrusted || event.defaultPrevented || !event.ctrlKey || event.metaKey ||
      event.altKey || event.shiftKey || event.getModifierState("AltGraph") ||
      event.isComposing || event.keyCode === 229 || !/^[^\x00-\x7f]$/u.test(event.key)) return;
  const code = event.code;
  if (code !== "KeyA" && code !== "KeyC" && code !== "KeyV" && code !== "KeyX") return;
  const target = event.target;
  const active = document.activeElement;
  if (!(target instanceof HTMLElement) || !(active instanceof HTMLElement) ||
      !active.contains(target) || target.closest(".terminal, .mc-field[data-composing]")) return;
  const editable = (active instanceof HTMLTextAreaElement && !active.disabled && !active.readOnly) ||
    (active instanceof HTMLInputElement && !active.disabled && !active.readOnly &&
     /^(text|search|email|url|tel|password)$/.test(active.type)) || active.isContentEditable;
  if (!editable) return;
  event.preventDefault();
  run(code);
}
