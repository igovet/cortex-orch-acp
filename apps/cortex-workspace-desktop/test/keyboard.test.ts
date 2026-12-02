import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { nativeEditKey } from "../src/keyboard";

// The desktop Vitest suite runs in Node. Stub only the DOM decisions the
// adapter reads; the native gesture and WebKit behavior are not simulated here.
class ElementStub {
  isContentEditable = false;
  ancestor = "";
  contains(target: unknown) { return target === this; }
  closest(selectors: string) { return selectors.split(", ").includes(this.ancestor) ? this : null; }
}

class TextAreaStub extends ElementStub {
  readOnly = false;
  disabled = false;
}

class InputStub extends ElementStub {
  type = "text";
  readOnly = false;
  disabled = false;
}

let field: InputStub;
let ownerDocument: { activeElement: ElementStub };
beforeEach(() => {
  field = new InputStub();
  ownerDocument = { activeElement: field };
  vi.stubGlobal("document", ownerDocument);
  vi.stubGlobal("HTMLElement", ElementStub);
  vi.stubGlobal("HTMLInputElement", InputStub);
  vi.stubGlobal("HTMLTextAreaElement", TextAreaStub);
});
afterEach(() => vi.unstubAllGlobals());

function press(overrides: Partial<KeyboardEvent> = {}) {
  const preventDefault = vi.fn();
  const run = vi.fn();
  const event = {
    key: "м", code: "KeyV", ctrlKey: true, isTrusted: true, target: field,
    getModifierState: () => false, preventDefault, ...overrides,
  } as KeyboardEvent;
  nativeEditKey(event, run);
  return { preventDefault, run };
}

it.each([["ф", "KeyA"], ["с", "KeyC"], ["м", "KeyV"], ["ч", "KeyX"]])(
  "requests only the fixed WebKit edit for a focused field (%s, %s)", (key, code) => {
    const { preventDefault, run } = press({ key, code });
    expect(preventDefault).toHaveBeenCalledOnce();
    expect(run.mock.calls).toEqual([[code]]);
  },
);

it("leaves undo, Latin bindings, synthetic keys, and composition outside the native bridge", () => {
  for (const override of [
    { key: "я", code: "KeyZ" }, { key: "v" }, { isTrusted: false },
    { isComposing: true }, { keyCode: 229 }, { defaultPrevented: true },
  ]) {
    const { preventDefault, run } = press(override);
    expect(preventDefault).not.toHaveBeenCalled();
    expect(run).not.toHaveBeenCalled();
  }
});

it("leaves unfocused, non-editable, and terminal controls alone", () => {
  const refuse = () => {
    const { preventDefault, run } = press();
    expect(preventDefault).not.toHaveBeenCalled();
    expect(run).not.toHaveBeenCalled();
  };
  ownerDocument.activeElement = new InputStub();
  refuse();
  ownerDocument.activeElement = field;
  field.type = "checkbox";
  refuse();
  field.type = "text";
  field.readOnly = true;
  refuse();
  field.readOnly = false;
  field.disabled = true;
  refuse();
  field.disabled = false;
  for (const ancestor of [".terminal", ".mc-field[data-composing]"]) {
    field.ancestor = ancestor;
    refuse();
  }
});
