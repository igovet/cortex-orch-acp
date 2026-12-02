import { createMemo, createSignal, onCleanup, type Accessor } from "solid-js";
import type { Decision, Task } from "@cortex/workspace-domain";
import { LIMITS } from "@cortex/workspace-contract";

const PREFIX = "cw.unsent-text.v1:";
/** UTF-16 units: the longest message the service accepts, counted in characters, may take two units each. */
const MAX_TEXT = LIMITS.textCharacters * 2;
/**
 * A draft this long is saved to storage once the owner pauses typing (and when the page is hidden or closed), not on every key:
 * each save writes the whole text synchronously, which is what made typing in a very long draft stutter. Until then the draft
 * lives in memory, where every read sees it.
 */
export const LAZY_CHARS = 20_000, LAZY_MS = 400;
const CACHED = 16;
type Draft = { text: string; version: string };
let edit = 0;
/** Raised when something other than a draft store changes stored drafts, so a store's remembered reads are not trusted. */
let epoch = 0;

const storage = () => {
  try { return typeof localStorage === "undefined" ? undefined : localStorage; } catch { return undefined; }
};
const validVersion = (value: string | null): value is string => !!value && /^[a-z0-9.-]{1,128}$/.test(value);
const versionKey = (id: string, version: string) => id + ":" + version;

export function createLocalDrafts(namespace: readonly string[]) {
  const volatile = new Map<string, Draft | null>();
  const [change, setChange] = createSignal(0);
  let generation = 0;
  const changed = () => { generation++; setChange(generation); };
  const failures = new Set<string>();
  const removed = new Set<string>();
  /** Drafts held in memory until the owner pauses: the stored version they replace, and the timer that saves them. */
  const lazy = new Map<string, { base: string | null; timer: ReturnType<typeof setTimeout> }>();
  const storageChanged = (event: StorageEvent) => { if (event.key === null || event.key.startsWith(PREFIX)) changed(); };
  const flushAll = () => { for (const id of [...lazy.keys()]) flush(id); };
  const hidden = () => { if (document.visibilityState === "hidden") flushAll(); };
  if (typeof window !== "undefined") {
    window.addEventListener("storage", storageChanged);
    window.addEventListener("pagehide", flushAll);
    document.addEventListener("visibilitychange", hidden);
    onCleanup(() => {
      window.removeEventListener("storage", storageChanged);
      window.removeEventListener("pagehide", flushAll);
      document.removeEventListener("visibilitychange", hidden);
      flushAll();
    });
  }
  const key = (parts: readonly (string | null)[]) => PREFIX + JSON.stringify([...namespace, ...parts]);
  // Reads are remembered until anything changes, so the many places that ask for the text at one moment read storage (and copy a long text) once.
  const remembered = new Map<string, { generation: number; epoch: number; draft: Draft | undefined }>();
  const read = (id: string): Draft | undefined => {
    change();
    const hit = remembered.get(id);
    if (hit && hit.generation === generation && hit.epoch === epoch) return hit.draft;
    const draft = load(id);
    remembered.delete(id);
    remembered.set(id, { generation, epoch, draft });
    if (remembered.size > CACHED) remembered.delete(remembered.keys().next().value as string);
    return draft;
  };
  const load = (id: string): Draft | undefined => {
    if (volatile.has(id)) return volatile.get(id) ?? undefined;
    try {
      const local = storage(), version = local?.getItem(id) ?? null;
      if (!validVersion(version)) return undefined;
      if (removed.has(versionKey(id, version))) return undefined;
      const text = local?.getItem(versionKey(id, version));
      return text && text.length <= MAX_TEXT ? {text, version} : undefined;
    } catch { return undefined; }
  };
  // Each version has its own content key. Deleting a version can never erase
  // another window's newer text even when the two touches race.
  const stopLazy = (id: string) => {
    const held = lazy.get(id);
    if (!held) return;
    clearTimeout(held.timer);
    lazy.delete(id);
    // The stored version this draft was replacing is of no use any more.
    if (held.base) { try { storage()?.removeItem(versionKey(id, held.base)); } catch { /* storage may be unavailable */ } }
  };
  const flush = (id: string) => {
    const held = lazy.get(id), draft = volatile.get(id);
    if (!held) return;
    clearTimeout(held.timer);
    lazy.delete(id);
    if (!draft) return;
    try {
      const local = storage();
      if (!local || draft.text.length > MAX_TEXT) throw new Error("draft storage unavailable");
      local.setItem(versionKey(id, draft.version), draft.text);
      local.setItem(id, draft.version);
      volatile.delete(id);
      failures.delete(id);
      if (held.base && held.base !== draft.version) { try { local.removeItem(versionKey(id, held.base)); } catch { /* storage may be unavailable */ } }
    } catch {
      // It stays in memory, flagged, and the next key tries again.
      failures.add(id);
      try { storage()?.removeItem(versionKey(id, draft.version)); } catch { /* storage may be unavailable */ }
    }
    changed();
  };
  const hold = (id: string, text: string, version: string) => {
    const earlier = lazy.get(id);
    if (earlier) clearTimeout(earlier.timer);
    let base = earlier ? earlier.base : null;
    if (!earlier) { try { const stored = storage()?.getItem(id) ?? null; base = validVersion(stored) ? stored : null; } catch { base = null; } }
    volatile.set(id, { text, version });
    lazy.set(id, { base, timer: setTimeout(() => flush(id), LAZY_MS) });
    changed();
  };
  const remove = (id: string, version: string) => {
    if (volatile.get(id)?.version === version) stopLazy(id);
    try {
      const local = storage();
      if (!local) throw new Error("storage unavailable");
      local.removeItem(versionKey(id, version));
      removed.delete(versionKey(id, version));
      if (volatile.get(id)?.version === version) { volatile.delete(id); failures.delete(id); }
    } catch {
      removed.add(versionKey(id, version));
      if (volatile.get(id)?.version === version) volatile.delete(id);
      failures.add(id);
    }
    changed();
  };
  return {
    key, read, flush,
    warning(id: string) { change(); return failures.has(id); },
    set(id: string, text: string) {
      const previous = read(id);
      if (!text) { stopLazy(id); if (previous) remove(id, previous.version); return; }
      const version = globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${++edit}-${Math.random()}`;
      if (text.length > LAZY_CHARS && text.length <= MAX_TEXT && storage()) { hold(id, text, version); return; }
      stopLazy(id);
      try {
        const local = storage();
        if (!local || text.length > MAX_TEXT) throw new Error("draft storage unavailable");
        local.setItem(versionKey(id, version), text);
        local.setItem(id, version);
        volatile.delete(id);
        failures.delete(id);
      } catch {
        volatile.set(id, { text, version });
        failures.add(id);
        try { storage()?.removeItem(versionKey(id, version)); } catch { /* storage may be unavailable */ }
      }
      if (previous) remove(id, previous.version);
      changed();
    },
    confirmed: remove,
  };
}
export type LocalDrafts = ReturnType<typeof createLocalDrafts>;

/** Remove local copies when the owner explicitly forgets the corresponding phone pairing. */
export function discardPairingDrafts(namespace: readonly string[]) {
  const prefix = PREFIX + JSON.stringify(namespace).slice(0, -1) + ",";
  try {
    const local = storage();
    if (!local) return;
    for (let n = local.length - 1; n >= 0; n--) {
      const key = local.key(n);
      if (key?.startsWith(prefix)) local.removeItem(key);
    }
    epoch++;
  } catch { /* storage is optional */ }
}

export function taskDraftScope(task: Task, machineId: string): readonly (string | null)[] {
  const binding = task.draftBinding;
  return [machineId, task.projectId, task.id, task.executionId,
    binding?.runtimeTaskId ?? null, binding?.ownerEpoch ?? null,
    binding?.sessionId ?? null];
}

export function questionDraftScope(base: readonly (string | null)[], ask: Pick<Decision, "id" | "draftBinding">) {
  const binding = ask.draftBinding;
  return [...(binding ? base.slice(0, 3) : base), "question", ask.id, binding?.executionId ?? null, binding?.ownerEpoch ?? null,
    binding?.sessionId ?? null, binding?.requirementRevision ?? null];
}

/** Park the exact submitted version behind the existing in-flight row. The
 * persistent copy stays available until a matching authoritative acknowledgement. */
export function createLocalInput(store: LocalDrafts | undefined, scope: Accessor<readonly (string | null)[] | undefined>) {
  const id = createMemo(() => { const parts = scope(); return parts && store ? store.key(parts) : undefined; });
  const [parked, park] = createSignal<string>();
  const record = () => { const current = id(); return current ? store?.read(current) : undefined; };
  return {
    enabled: () => !!id(),
    text: () => { const saved = record(); return saved && saved.version !== parked() ? saved.text : ""; },
    hasDraft: () => !!record(),
    warning: () => { const key = id(); return key ? store?.warning(key) : undefined; },
    set(text: string) { const key = id(); if (key) store?.set(key, text); },
    snapshot() {
      const key = id(), version = record()?.version;
      if (!key || !version || !store) return undefined;
      // A sent draft stays saved until the machine acknowledges it, so a long one still held in memory is saved now.
      store.flush(key);
      return { version, park: () => park(version), confirm: () => store.confirmed(key, version) };
    },
  };
}
