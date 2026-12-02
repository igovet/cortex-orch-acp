// @vitest-environment jsdom
import { createRoot } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LIMITS } from "@cortex/workspace-contract";
import { createLocalDrafts, createLocalInput, LAZY_CHARS, LAZY_MS } from "../src/local-drafts";

let dispose: (() => void) | undefined;
beforeEach(() => { localStorage.clear(); vi.useFakeTimers(); });
afterEach(() => { dispose?.(); dispose = undefined; vi.useRealTimers(); vi.restoreAllMocks(); });
const drafts = () => createRoot(d => { dispose = d; return createLocalDrafts(["m"]); });
const stored = () => Object.keys(localStorage).sort();

describe("local drafts of very long text", () => {
  it("keeps a draft far past the old 32,000 characters", () => {
    const store = drafts(), id = store.key(["p", "t"]);
    const long = "w".repeat(LIMITS.textCharacters);
    expect(long.length).toBeGreaterThan(32_000);
    store.set(id, long);
    expect(store.read(id)?.text).toBe(long);
    vi.advanceTimersByTime(LAZY_MS);
    expect(store.read(id)?.text).toBe(long);
    expect(store.warning(id)).toBe(false);
  });

  it("writes a short draft at once, as before", () => {
    const store = drafts(), id = store.key(["p", "t"]);
    store.set(id, "hello");
    expect(localStorage.getItem(`${id}:${localStorage.getItem(id)}`)).toBe("hello");
    store.set(id, "hello again");
    expect(stored()).toHaveLength(2);
  });

  it("holds a long draft in memory per key and saves it once, when typing pauses", () => {
    const store = drafts(), id = store.key(["p", "t"]);
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    for (let n = 1; n <= 30; n++) store.set(id, "x".repeat(LAZY_CHARS + n));
    expect(setItem).not.toHaveBeenCalled();
    expect(store.read(id)?.text.length).toBe(LAZY_CHARS + 30);
    vi.advanceTimersByTime(LAZY_MS - 1);
    expect(setItem).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(setItem).toHaveBeenCalledTimes(2);
    const version = localStorage.getItem(id)!;
    expect(localStorage.getItem(`${id}:${version}`)?.length).toBe(LAZY_CHARS + 30);
    expect(stored()).toHaveLength(2);
    expect(store.read(id)?.text.length).toBe(LAZY_CHARS + 30);
  });

  it("saves a held draft when the page is hidden or closed", () => {
    const store = drafts(), id = store.key(["p", "t"]);
    store.set(id, "x".repeat(LAZY_CHARS + 1));
    expect(stored()).toHaveLength(0);
    window.dispatchEvent(new Event("pagehide"));
    expect(stored()).toHaveLength(2);
    store.set(id, "y".repeat(LAZY_CHARS + 2));
    expect(stored()).toHaveLength(2);
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    document.dispatchEvent(new Event("visibilitychange"));
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
    expect(localStorage.getItem(`${id}:${localStorage.getItem(id)}`)?.[0]).toBe("y");
    expect(stored()).toHaveLength(2);
  });

  it("leaves no stored copy behind when a long draft shrinks, is cleared or is confirmed", () => {
    const store = drafts(), id = store.key(["p", "t"]);
    store.set(id, "a".repeat(LAZY_CHARS + 1));
    vi.advanceTimersByTime(LAZY_MS);
    store.set(id, "b".repeat(LAZY_CHARS + 2));
    store.set(id, "short again");
    expect(stored()).toHaveLength(2);
    expect(store.read(id)?.text).toBe("short again");
    store.set(id, "c".repeat(LAZY_CHARS + 3));
    vi.advanceTimersByTime(LAZY_MS);
    store.set(id, "");
    vi.advanceTimersByTime(LAZY_MS);
    expect(store.read(id)).toBeUndefined();
    // Only the pointer remains; no copy of any version's text.
    expect(stored().filter(k => k !== id)).toEqual([]);
    store.set(id, "d".repeat(LAZY_CHARS + 4));
    const version = store.read(id)!.version;
    store.confirmed(id, version);
    vi.advanceTimersByTime(LAZY_MS);
    expect(store.read(id)).toBeUndefined();
    expect(localStorage.getItem(`${id}:${version}`)).toBeNull();
  });

  it("saves a long draft before it is sent, so the sent copy is the saved one", () => {
    const store = createRoot(d => { dispose = d; return createLocalDrafts(["m"]); });
    const input = createRoot(d => createLocalInput(store, () => ["p", "t"]));
    input.set("z".repeat(LAZY_CHARS + 5));
    expect(stored()).toHaveLength(0);
    const sent = input.snapshot()!;
    expect(stored()).toHaveLength(2);
    expect(localStorage.getItem(`${store.key(["p", "t"])}:${sent.version}`)?.length).toBe(LAZY_CHARS + 5);
    sent.confirm();
    expect(input.text()).toBe("");
  });

  it("reads a draft once for the many places that ask for it", () => {
    const store = drafts(), id = store.key(["p", "t"]);
    store.set(id, "some words");
    const getItem = vi.spyOn(Storage.prototype, "getItem");
    for (let n = 0; n < 20; n++) store.read(id);
    expect(getItem.mock.calls.length).toBeLessThanOrEqual(2);
  });

  it("keeps the in-memory draft and flags it when storage refuses the text", () => {
    const store = drafts(), id = store.key(["p", "t"]);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new DOMException("full", "QuotaExceededError"); });
    store.set(id, "q".repeat(LAZY_CHARS + 1));
    vi.advanceTimersByTime(LAZY_MS);
    expect(store.read(id)?.text.length).toBe(LAZY_CHARS + 1);
    expect(store.warning(id)).toBe(true);
  });
});
