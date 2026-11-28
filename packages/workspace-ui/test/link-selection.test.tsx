// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { render } from "solid-js/web";
import { afterEach, expect, it, vi } from "vitest";
import { WsContext, type Ws } from "../src/ctx";
import { A } from "../src/kit";
import { installLinkSelection, installLinkSelectionCopy } from "../src/link-selection";
import { ResultLink } from "../src/result-links";

let dispose: (() => void) | undefined;
afterEach(() => {
  dispose?.();
  dispose = undefined;
  document.getSelection()?.removeAllRanges();
  document.body.replaceChildren();
});
function select(start: Node, from: number, end: Node, to: number) {
  const range = document.createRange();
  range.setStart(start, from);
  range.setEnd(end, to);
  const selection = document.getSelection()!;
  selection.removeAllRanges();
  selection.addRange(range);
}
const click = (element: Element, detail = 1) => element.dispatchEvent(new MouseEvent("click", {
  bubbles: true, cancelable: true, detail,
}));

it("allows selection in the timeline and sidebar without turning buttons or tabs into selectable text", () => {
  // jsdom models the cascade, not layout or drag hit-testing. Load the shipped selection rules.
  const style = document.createElement("style");
  style.textContent = ["mockup-styles.css", "workspace.css"].flatMap(file =>
    readFileSync(`src/${file}`, "utf8").split("\n")
      .filter(line => line.includes(" user-select: ") && line.trimEnd().endsWith("}")),
  ).join("\n");
  const root = document.body.appendChild(document.createElement("div"));
  root.innerHTML = '<div class="tl-in"><a href="/result"><code>src/file.ts</code></a><button>Open report</button><a href="/plan" role="tab">Plan</a></div><aside class="sidebar"><a href="/task">Task</a></aside>';
  document.body.appendChild(style);
  // Resolve the matching shipped rules rather than the environment's computed style,
  // which can use the jsdom wrapper's default for the non-inherited user-select property.
  const rules = Array.from(style.sheet!.cssRules).filter((rule): rule is CSSStyleRule => "selectorText" in rule);
  const directives = (selector: string) => {
    const element = root.querySelector(selector)!;
    return rules.filter(rule => element.matches(rule.selectorText)).map(rule => rule.style.getPropertyValue("user-select"));
  };
  expect(directives(".tl-in a")).toEqual(["text"]);
  expect(directives(".sidebar a")).toEqual(["text"]);
  expect(directives("button")).toEqual(["none", "none"]);
  expect(directives('[role="tab"]')).toEqual(["none"]);
});

it("keeps navigation and result handoff on ordinary clicks, not on a pointer release over selected link text", () => {
  const go = vi.fn(), openResultTarget = vi.fn(async () => {}), parentClick = vi.fn(), ownClick = vi.fn();
  const ws = { go, openResultTarget } as unknown as Ws;
  const root = document.body.appendChild(document.createElement("div"));
  dispose = render(() => <WsContext.Provider value={ws}>
    <div onClick={parentClick}>
      <A to="/workspace" onClick={ownClick}>Workspace</A>
      <ResultLink href="https://example.test/report"><code>Report</code></ResultLink>
    </div>
  </WsContext.Provider>, root);
  const [nav, result] = [...root.querySelectorAll("a")];
  for (const [anchor, text] of [[nav, nav.firstChild!], [result, result.querySelector("code")!.firstChild!]] as const) {
    expect(anchor.getAttribute("draggable")).toBe("false");
    select(text, 1, text, 4);
    expect(document.getSelection()!.toString()).toBe(text.textContent!.slice(1, 4));
    expect(click(anchor)).toBe(false);
  }
  expect(parentClick).not.toHaveBeenCalled();
  expect(ownClick).not.toHaveBeenCalled();
  expect(go).not.toHaveBeenCalled();
  expect(openResultTarget).not.toHaveBeenCalled();

  select(result.querySelector("code")!.firstChild!, 0, result.querySelector("code")!.firstChild!, 4);
  click(nav); // A selection elsewhere does not interfere.
  expect(go).toHaveBeenCalledExactlyOnceWith("/workspace");
  expect(ownClick).toHaveBeenCalledTimes(1);
  click(result, 0); // Keyboard activation works even with a selection.
  expect(openResultTarget).toHaveBeenCalledExactlyOnceWith({ kind: "url", url: "https://example.test/report" });
});

function pointer(target: Element, type: string, options: PointerEventInit = {}) {
  return target.dispatchEvent(new PointerEvent(type, {
    bubbles: true, cancelable: true, pointerType: "mouse", pointerId: 1, isPrimary: true, button: 0, ...options,
  }));
}
function move(target: Element, clientX: number) {
  return target.dispatchEvent(new MouseEvent("mousemove", { bubbles: true, cancelable: true, buttons: 1, clientX }));
}

it("selects forward and backward from a nested link label and swallows the drag release, even after collapsing", () => {
  document.body.innerHTML = '<p><a href="#path"><code>path.ts</code></a> after</p>';
  const link = document.querySelector("a")!, label = link.firstElementChild!, paragraph = link.parentElement!;
  const caret = vi.fn((x: number) => {
    const range = document.createRange();
    range.setStart(x > 30 ? paragraph.lastChild! : label.firstChild!, x > 30 ? 3 : x >= 15 ? 5 : 1);
    return range;
  });
  Object.defineProperty(document, "caretRangeFromPoint", { value: caret, configurable: true });
  const activated = vi.fn((event: Event) => event.preventDefault());
  link.addEventListener("click", activated);
  const stop = installLinkSelection(document, async () => true);
  dispose = () => { stop(); Reflect.deleteProperty(document, "caretRangeFromPoint"); };

  pointer(label, "pointerdown", { clientX: 10 });
  expect(move(label, 13)).toBe(true);
  expect(document.getSelection()!.toString()).toBe("");
  expect(move(paragraph, 40)).toBe(false);
  expect(document.getSelection()!.toString()).toBe("ath.ts af");
  expect(move(label, 10)).toBe(false);
  expect(document.getSelection()!.isCollapsed).toBe(true);
  pointer(label, "pointerup");
  expect(click(link)).toBe(false);
  expect(activated).not.toHaveBeenCalled();

  pointer(label, "pointerdown", { clientX: 20 });
  move(label, 10);
  expect(document.getSelection()!.toString()).toBe("ath.");
  expect(document.getSelection()!.anchorOffset).toBe(5);
  pointer(label, "pointercancel");
  expect(move(paragraph, 40)).toBe(true);
  click(link, 0);
  expect(activated).toHaveBeenCalledTimes(1);

  pointer(label, "pointerdown", { clientX: 10, ctrlKey: true });
  expect(move(label, 20)).toBe(true);
  click(link);
  expect(activated).toHaveBeenCalledTimes(2);
  dispose();
  dispose = undefined;
  caret.mockClear();
  pointer(label, "pointerdown");
  expect(caret).not.toHaveBeenCalled();
});

it("cancels a native drag-and-drop only during a tracked press and recovers when an engine omits the next pointerdown", async () => {
  document.body.innerHTML = '<p>before <a href="#path"><code>src/example/file.ts</code></a> after</p>';
  const link = document.querySelector("a")!, label = link.firstElementChild!, paragraph = link.parentElement!;
  Object.defineProperty(document, "caretRangeFromPoint", {
    configurable: true,
    value: (x: number) => {
      const range = document.createRange();
      range.setStart(label.firstChild!, Math.min(Math.floor(x / 5), 19));
      return range;
    },
  });
  const activated = vi.fn((event: Event) => event.preventDefault());
  link.addEventListener("click", activated);
  const stop = installLinkSelection(document, async () => true);
  dispose = () => { stop(); Reflect.deleteProperty(document, "caretRangeFromPoint"); };
  const drag = (target: Element, type = "dragstart") => target.dispatchEvent(new Event(type, { bubbles: true, cancelable: true }));
  const mouse = (target: Element, type: string) => target.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, buttons: 1 }));

  // No tracked press: drag-and-drop elsewhere keeps its native behaviour.
  expect(drag(label)).toBe(true);
  expect(drag(paragraph)).toBe(true);

  // A press in the middle of the link, then a drag that extends the selection over the press point.
  pointer(label, "pointerdown", { clientX: 50 });
  mouse(label, "mousedown");
  expect(move(label, 80)).toBe(false);
  expect(document.getSelection()!.toString()).toBe("e/file");
  expect(drag(label)).toBe(false);
  expect(drag(paragraph)).toBe(false);
  pointer(label, "pointerup");
  expect(drag(label)).toBe(true);
  expect(click(link)).toBe(false);
  expect(activated).not.toHaveBeenCalled();

  // The next ordinary click activates the link after the multi-click interval.
  pointer(label, "pointerdown", { clientX: 50 });
  mouse(label, "mousedown");
  pointer(label, "pointerup");
  click(link);
  await vi.waitFor(() => expect(activated).toHaveBeenCalledTimes(1));

  // A tracked press cancelled by the engine no longer cancels a later drag.
  pointer(label, "pointerdown", { clientX: 50 });
  pointer(label, "pointercancel");
  expect(drag(label)).toBe(true);

  // An engine that started a native drag reports dragend, then no pointerdown for the next press.
  pointer(label, "pointerdown", { clientX: 50 });
  mouse(label, "mousedown");
  move(label, 80);
  drag(label, "dragend");
  click(link);
  expect(activated).toHaveBeenCalledTimes(2);

  // Without dragend, a mousedown that no pointerdown preceded still clears the stale drag.
  pointer(label, "pointerdown", { clientX: 50 });
  mouse(label, "mousedown");
  move(label, 80);
  mouse(label, "mousedown");
  expect(drag(label)).toBe(true);
  click(link);
  expect(activated).toHaveBeenCalledTimes(3);

  // The compatibility mousedown after a touch hold keeps the copy-menu click suppression.
  document.getSelection()!.removeAllRanges();
  pointer(label, "pointerdown", { pointerType: "touch" });
  pointer(label, "pointercancel", { pointerType: "touch" });
  expect(pointer(label, "contextmenu", { pointerType: "touch" })).toBe(false);
  mouse(label, "mousedown");
  expect(click(link)).toBe(false);
  expect(activated).toHaveBeenCalledTimes(3);

  dispose();
  dispose = undefined;
  pointer(label, "pointerdown", { clientX: 50 });
  expect(drag(label)).toBe(true);
});

it("offers to copy the visible label after a touch hold and does not intercept mouse context menus", async () => {
  document.body.innerHTML = '<a href="#destination"><code>visible label</code></a>';
  const link = document.querySelector("a")!, label = link.firstElementChild!;
  const copy = vi.fn<() => Promise<boolean>>().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  dispose = installLinkSelection(document, copy);
  const context = (pointerType: string) => pointer(label, "contextmenu", { pointerType });
  expect(context("mouse")).toBe(true);
  expect(document.getSelection()!.toString()).toBe("");
  pointer(label, "pointerdown", { pointerType: "touch" });
  pointer(label, "pointercancel", { pointerType: "touch" });
  expect(context("touch")).toBe(false);
  expect(document.getSelection()!.toString()).toBe("visible label");
  expect(click(link)).toBe(false);

  const copyButton = document.querySelector("button")!;
  expect(copyButton.textContent).toBe("Copy link text");
  pointer(copyButton, "pointerdown", { pointerType: "touch" });
  click(copyButton);
  await Promise.resolve();
  expect(document.querySelector("[aria-live]")?.textContent).toBe("Not copied. Try again.");
  click(copyButton);
  await Promise.resolve();
  expect(copy).toHaveBeenNthCalledWith(2, "visible label");
  expect(copyButton.isConnected).toBe(false);
});

it("copies the visible selection across a link as plain text and leaves editor and unrelated copies alone", () => {
  const root = document.body.appendChild(document.createElement("p"));
  root.innerHTML = 'before <a href="/destination"><code>visible path</code></a> after';
  const input = document.body.appendChild(document.createElement("input"));
  dispose = installLinkSelectionCopy(document);
  function copyFrom(element: Element) {
    const data = new Map([["text/html", "<b>rich text</b>"]]);
    const clipboardData = { clearData: () => data.clear(), setData: (type: string, value: string) => data.set(type, value) };
    const event = Object.assign(new Event("copy", { bubbles: true, cancelable: true }), { clipboardData });
    return { native: element.dispatchEvent(event), data: [...data] };
  }

  select(root.firstChild!, 2, root.lastChild!, 3);
  expect(copyFrom(document.body)).toEqual({ native: false, data: [["text/plain", "fore visible path af"]] });
  expect(copyFrom(input).native).toBe(true);
  const text = root.querySelector("code")!.firstChild!;
  select(text, 0, text, 7);
  expect(copyFrom(document.body)).toEqual({ native: false, data: [["text/plain", "visible"]] });
  select(root.firstChild!, 0, root.firstChild!, 3);
  expect(copyFrom(document.body).native).toBe(true);
  select(text, 0, text, 7);
  dispose();
  dispose = undefined;
  expect(copyFrom(document.body).native).toBe(true);
});

it("keeps double and triple mouse presses on the page, with immediate keyboard and modified clicks", () => {
  vi.useFakeTimers();
  const link = document.body.appendChild(document.createElement("a"));
  link.href = "#file";
  link.textContent = "notes.txt";
  Object.defineProperty(document, "caretRangeFromPoint", { configurable: true, value: () => {
    const range = document.createRange(); range.setStart(link.firstChild!, 2); return range;
  } });
  const activated = vi.fn((e: Event) => e.preventDefault());
  link.addEventListener("click", activated);
  const stop = installLinkSelection(document, async () => true);
  const press = (detail: number) => {
    pointer(link, "pointerdown");
    link.dispatchEvent(new MouseEvent("mousedown", { detail, bubbles: true }));
    pointer(link, "pointerup");
    click(link, detail);
  };
  try {
    press(1); vi.advanceTimersByTime(100); press(2); press(3); vi.runAllTimers();
    expect(activated).not.toHaveBeenCalled();
    expect(String(document.getSelection())).toBe("notes.txt");
    click(link, 0); expect(activated).toHaveBeenCalledTimes(1);
    pointer(link, "pointerdown", { ctrlKey: true });
    link.dispatchEvent(new MouseEvent("click", { detail: 1, ctrlKey: true, bubbles: true, cancelable: true }));
    expect(activated).toHaveBeenCalledTimes(2);
    press(1); expect(activated).toHaveBeenCalledTimes(2);
    vi.runAllTimers(); expect(activated).toHaveBeenCalledTimes(3);
    press(1); link.remove(); vi.runAllTimers(); expect(activated).toHaveBeenCalledTimes(3);
  } finally { stop(); Reflect.deleteProperty(document, "caretRangeFromPoint"); vi.useRealTimers(); }
});
