// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installSidebarSwipe } from "../src/sidebar-swipe";

const point = (clientX: number, clientY = 80, identifier = 1) => ({ clientX, clientY, identifier });
function touch(target: Element, type: string, at: number, points: ReturnType<typeof point>[], ended = false) {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperties(event, {
    timeStamp: { value: at }, touches: { value: ended ? [] : points }, changedTouches: { value: points },
  });
  expect(target.dispatchEvent(event)).toBe(true); // Never cancel native handling.
}

describe("sidebar touch recognition", () => {
  let target: HTMLElement, box: HTMLElement, dispose: () => void;
  let mode: "open" | "close" | null;
  const commit = vi.fn();
  const swipe = (from = point(120), to = point(215), duration = 300) => {
    touch(target, "touchstart", 0, [from]);
    touch(target, "touchend", duration, [to], true);
  };

  beforeEach(() => {
    document.body.innerHTML = '<div style="overflow-x: auto"><table><tbody><tr><td>Cell</td></tr></tbody></table></div>';
    box = document.body.firstElementChild as HTMLElement;
    target = box.querySelector("td")!;
    mode = "open";
    commit.mockClear();
    dispose = installSidebarSwipe({ mode: () => mode, commit });
  });
  afterEach(() => {
    dispose();
    document.getSelection()?.removeAllRanges();
    document.body.replaceChildren();
  });

  it("opens after deliberate rightward travel or a shorter fast flick; closes only leftward", () => {
    swipe();
    swipe(point(120), point(160), 60);
    swipe(point(120), point(160), 200);
    swipe(point(120), point(149), 20);
    mode = "close";
    swipe();
    swipe(point(290), point(200, 91));
    expect(commit.mock.calls).toEqual([["open"], ["open"], ["close"]]);
  });

  it("leaves an ancestor table scroller in charge until a new gesture starts at its left edge", () => {
    Object.defineProperties(box, { clientWidth: { value: 150 }, scrollWidth: { value: 450 } });
    box.scrollLeft = 80;
    touch(target, "touchstart", 0, [point(120)]);
    box.scrollLeft = 0;
    touch(target, "touchend", 200, [point(215)], true);
    expect(commit).not.toHaveBeenCalled();
    swipe();
    expect(commit).toHaveBeenCalledOnce();
  });

  it.each(["none", "pan-y pinch-zoom"])("leaves a pan surface with touch-action: %s in charge", action => {
    // jsdom does not model browser touch-action or pointer panning.
    box.style.overflowX = "hidden";
    const computed = window.getComputedStyle.bind(window);
    const styles = vi.spyOn(window, "getComputedStyle").mockImplementation(el => {
      const style = computed(el);
      if (el === box) Object.defineProperty(style, "touchAction", { value: action });
      return style;
    });
    try {
      touch(target, "touchstart", 0, [point(120)]);
      touch(target, "touchmove", 40, [point(185)]);
      touch(target, "touchend", 300, [point(215)], true);
      swipe(point(120), point(160), 60);
      expect(commit).not.toHaveBeenCalled();
    } finally {
      styles.mockRestore();
    }
    swipe();
    expect(commit).toHaveBeenCalledExactlyOnceWith("open");
  });

  it("does not reinterpret vertical intent, a diagonal, a system-edge swipe, or cancelled/multitouch input", () => {
    swipe(point(120), point(215, 160));
    swipe(point(12));
    swipe(point(window.innerWidth - 10), point(window.innerWidth + 90));
    touch(target, "touchstart", 0, [point(120)]);
    touch(target, "touchmove", 40, [point(126, 115)]);
    touch(target, "touchend", 300, [point(235, 115)], true);
    touch(target, "touchstart", 0, [point(120)]);
    touch(target, "touchstart", 40, [point(125), point(135, 80, 2)]);
    touch(target, "touchend", 300, [point(235)], true);
    touch(target, "touchstart", 0, [point(120)]);
    touch(target, "touchcancel", 40, [point(130)], true);
    touch(target, "touchend", 300, [point(235)], true);
    expect(commit).not.toHaveBeenCalled();
  });

  it("leaves editors and selection alone and discards a gesture when its surface closes or unmounts", () => {
    target.innerHTML = "<div contenteditable><span>Editor</span></div>";
    target = target.querySelector("span")!;
    swipe();
    target = box.querySelector("td")!;
    document.getSelection()!.selectAllChildren(target);
    swipe();
    document.getSelection()!.removeAllRanges();
    touch(target, "touchstart", 0, [point(120)]);
    mode = null;
    touch(target, "touchend", 300, [point(215)], true);
    mode = "open";
    dispose();
    swipe();
    expect(commit).not.toHaveBeenCalled();
  });
});
