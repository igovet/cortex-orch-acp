// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { nativeHistoryKey, shortcutKey } from "../src/markdown-field";

const key = (key: string, code: string, options: KeyboardEventInit = {}) =>
  new KeyboardEvent("keydown", { key, code, ctrlKey: true, cancelable: true, bubbles: true, ...options });

describe("keyboard shortcuts outside the Latin layout", () => {
  afterEach(() => {
    document.body.replaceChildren();
    vi.restoreAllMocks();
  });

  it("falls back to physical letters and digits, but retains working Latin keys", () => {
    expect(shortcutKey(key("л", "KeyK"))).toBe("k");
    expect(shortcutKey(key("Т", "KeyN", { ctrlKey: false, metaKey: true, shiftKey: true }))).toBe("n");
    expect(shortcutKey(key("٢", "Digit2"))).toBe("2");
    expect(shortcutKey(key("z", "KeyY"))).toBe("z");
    expect(shortcutKey(key("л", "KeyK", { ctrlKey: false }))).toBe("л");
    expect(shortcutKey(key("л", "KeyK", { altKey: true }))).toBe("л");
    expect(shortcutKey(key("л", "KeyK", { isComposing: true }))).toBe("");
  });

  it("applies native undo/redo only to the focused editable and leaves clipboard events to the browser", () => {
    const field = document.body.appendChild(document.createElement("textarea"));
    const command = vi.fn(() => true);
    Object.defineProperty(document, "execCommand", { configurable: true, value: command });
    document.addEventListener("keydown", nativeHistoryKey);
    try {
      expect(field.dispatchEvent(key("я", "KeyZ"))).toBe(true);
      field.focus();
      expect(field.dispatchEvent(key("я", "KeyZ"))).toBe(false);
      expect(field.dispatchEvent(key("Я", "KeyZ", { shiftKey: true }))).toBe(false);
      expect(field.dispatchEvent(key("н", "KeyY"))).toBe(false);
      for (const [letter, code] of [["м", "KeyV"], ["с", "KeyC"], ["ч", "KeyX"], ["ф", "KeyA"]]) {
        expect(field.dispatchEvent(key(letter, code))).toBe(true);
      }
      field.readOnly = true;
      expect(field.dispatchEvent(key("я", "KeyZ"))).toBe(true);
      field.readOnly = false;
      const terminal = document.body.appendChild(document.createElement("section"));
      terminal.className = "terminal";
      terminal.appendChild(field).focus();
      expect(field.dispatchEvent(key("я", "KeyZ"))).toBe(true);
      expect(command.mock.calls).toEqual([["undo"], ["redo"], ["redo"]]);
    } finally {
      document.removeEventListener("keydown", nativeHistoryKey);
      Reflect.deleteProperty(document, "execCommand");
    }
  });
});
