import { refOf } from "./attachment-reference";
// @vitest-environment jsdom
import { createSignal } from "solid-js";
import { render } from "solid-js/web";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptySession, emptyWorkspace, LOCAL_MACHINE_ID, type Message, type ReviewComment, type Task, type Worker, type WorkspaceCommand } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { Composer } from "../src/composer";
import { MAX_ATTACHMENT_BYTES, MAX_TEXT_CHARACTERS, PASTE_ATTACH_CHARS } from "../src/attachments";
import { MIRROR_MAX_CHARS } from "../src/markdown-field";
import { COPY } from "../src/copy";
import { WsContext, type Ws } from "../src/ctx";
import { Diff } from "../src/diff";
import { ReviewDialogs, type WsDialog } from "../src/dialogs";
import { createRealPort } from "../src/port/real";
import { sessionModel } from "../src/session-model";
import { createSettingsState } from "../src/settings-state";
import { createWorkspaceStore } from "../src/store";
import { capabilitiesWire, draftTask, flush, projection, scriptedPort, scriptedTransport, snapshot, stoppedMerge, wireDecision, wireTask, withTask } from "./support";

const OFFERED = ["capabilities.get", "project.snapshot", "tasks.create", "tasks.start", "decisions.list", "decisions.answer", "results.get", "executions.get", "history.page"];
const png = { name: "clip.png", mimeType: "image/png", data: btoa("fixture png") };
const NEW_TASK = `/m/${LOCAL_MACHINE_ID}/new?project=p`, NEW_SPRINT = `${NEW_TASK}&kind=sprint`, TASK = `/m/${LOCAL_MACHINE_ID}/t/task-1`;

type Sent = Record<string, unknown>;
function machine(options: { attachments?: boolean; started?: boolean; product?: { sprints?: Sent[]; messages?: Partial<Message>[] }; history?: Sent[]; saved?: typeof png[]; nativeClipboard?: typeof png[]; decisions?: Sent[]; workers?: Sent[] } = {}) {
  const product = { tasks: {}, sprints: (options.product?.sprints ?? []) as Sent[], messages: (options.product?.messages ?? []) as Partial<Message>[] };
  const history = options.history ?? [];
  const config = structuredClone(emptyWorkspace().machines[0].config);
  config.surfaces.user_defaults = { ...config.surfaces.user_defaults, coordinator: { engine: "claude-agent-acp", model: "opus", effort: "high", parameters: {} }, mode: "auto", language: "ru" };
  config.catalogue["claude-agent-acp"].models = [{ id: "opus", label: "Opus", efforts: ["medium", "high"], observed: true }];
  config.setup["claude-agent-acp"].status = "connected";
  config.surfaces.routing.engines["claude-agent-acp"].enabled = ["opus"];
  const tasks = options.started === false ? [wireTask()] : [wireTask({ executionId: "e", phase: "execution", runtimeState: "EXECUTING", executionState: "running" })];
  const s = scriptedTransport({
    "service.capabilities": () => ({ methods: ["machine.call", "executions.control", "native.clipboard_image", "native.take_dropped_files", "native.save_attachment"], machine: true }),
    "projects.list": () => [{ projectId: "p", displayName: "Cedar", canonicalRoot: "/cedar", activation: {} }],
    "capabilities.get": () => ({ ...capabilitiesWire(OFFERED), attachments: options.attachments !== false }),
    "project.snapshot": () => snapshot(String(4 + history.length), tasks),
    "decisions.list": () => ({ items: options.decisions ?? [], nextCursor: null, highWatermark: "4" }),
    "decisions.answer": message => ({ requestId: (message as { requestId: string }).requestId, outcome: "recorded", target: "d", entityVersion: "3", recordedAt: "2026-11-09T00:00:00Z" }),
    "history.page": () => ({ items: history, nextCursor: null, highWatermark: String(history.length) }),
    "executions.get": () => ({ executionId: "e", taskId: "task-1", version: "2", runtimeTaskId: "r", acpSessionId: "s", runtimePlanRevision: "0", ownerEpoch: "3", state: "running", warnings: [], resultId: null }),
    "executions.prompt": () => ({ outcome: "recorded" }),
    "executions.control": () => ({ outcome: "recorded" }),
    "tasks.create": message => ({ requestId: (message as { requestId: string }).requestId, outcome: "recorded", target: "task-2", entityVersion: "1", recordedAt: "2026-11-09T00:00:00Z" }),
    "native.clipboard_image": () => options.nativeClipboard ?? [],
    "native.take_dropped_files": () => [],
    "native.save_attachment": () => ({ path: "/home/owner/clip.png" }),
    "machine.call": message => {
      const { op, params } = message as { op: string; params?: Sent & { action?: string; message?: Partial<Message>; messageId?: string; attachments?: boolean } };
      if (op === "product.read") return { ok: true, result: params?.attachments ? options.saved ?? [] : product };
      if (op === "product.message" && params?.action === "add") { product.messages.push(params.message!); return { ok: true, result: {} }; }
      if (op === "product.message" && params?.action === "remove") { product.messages = product.messages.filter(m => m.id !== params.messageId); return { ok: true, result: {} }; }
      if (op === "product.sprint" && params?.action === "create") { product.sprints.push({ id: "sp", projectId: "p", description: params.description, attachments: params.attachments, title: "S", planning: "planning", runMode: "manual", targetBranch: null, conversation: [], plan: null, materializedVersion: null, taskIds: [], queueState: "idle", pauseReason: null }); return { ok: true, result: { sprintId: "sp" } }; }
      if (op === "repo.snapshot") return { ok: true, result: { projectId: "p", remote: "", tree: [], sources: {}, commits: [], branches: [], fetchedAt: null, openBranch: "main", defaultBranch: "main", checkouts: [] } };
      if (op === "workers") return { ok: true, result: options.workers ?? [] };
      if (op === "overview") return { ok: true, result: { name: "Desk", retentionDays: 30, autoArchiveDays: 7, worktreeRoot: "~/t", version: "1", diskMb: 2, storage: [], cleanup: null, diagnostics: null } };
      if (op === "config.read") return { ok: true, result: { config, connections: [], tokens: {}, usage: [] } };
      if (op === "project.config.read") return { ok: true, result: { value: { revisions: {} }, tokens: {} } };
      return { ok: true, result: {} };
    },
  });
  return s;
}

let dispose: (() => void) | undefined;
beforeEach(() => { localStorage.clear(); sessionStorage.clear(); });
afterEach(() => { dispose?.(); dispose = undefined; document.body.innerHTML = ""; });
const settled = async () => { for (let i = 0; i < 12; i++) await flush(); };
async function open(s: ReturnType<typeof machine>, path: string) {
  history.replaceState(null, "", path);
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={createRealPort({ transport: s.transport, actorId: "owner", registry: true })} />, root);
  await settled();
}
const $ = <T extends Element = HTMLElement>(selector: string) => document.querySelector<T>(selector);
// A text button by its words, or an icon button, such as the paper plane, by its accessible name.
const button = (text: string) => [...document.querySelectorAll<HTMLButtonElement>("button")].find(b => b.textContent?.trim().startsWith(text) || b.getAttribute("aria-label") === text)!;
const fill = (label: string, value: string) => { const el = $<HTMLTextAreaElement>(`[aria-label="${label}"]`)!; el.value = value; el.dispatchEvent(new Event("input", { bubbles: true })); };
const calls = (s: ReturnType<typeof machine>, op: string) => s.calls.filter(c => c.operation === op);
const machineCalls = (s: ReturnType<typeof machine>, op: string) => s.calls.filter(c => c.operation === "machine.call" && (c.message as { op: string }).op === op).map(c => (c.message as { params: Sent }).params);

/** The clipboard a real paste event carries in WebKitGTK. */
function paste(target: Element, clipboard: { types?: string[]; files?: File[]; items?: unknown[]; text?: string }) {
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", { value: { types: clipboard.types ?? [], files: clipboard.files ?? [], items: clipboard.items ?? [], getData: (type: string) => type === "text/plain" ? clipboard.text ?? "" : "" } });
  target.dispatchEvent(event);
  return event;
}
function pick(form: ParentNode, files: File[]) {
  const input = form.querySelector<HTMLInputElement>('input[type="file"]')!;
  Object.defineProperty(input, "files", { configurable: true, value: files });
  input.dispatchEvent(new Event("change", { bubbles: true }));
}
/** A question's option button by its label (the button also shows its number). */
const optionOf = (label: string) => [...document.querySelectorAll<HTMLButtonElement>('button[role="radio"]')].find(b => b.querySelector(".t")?.textContent?.startsWith(label))!;
const field = (label: string) => $<HTMLTextAreaElement>(`[aria-label="${label}"]`)!;
const alertText = (scope: ParentNode = document) => scope.querySelector('[role="alert"]')?.textContent ?? "";

describe("pasting into a form", () => {
  it("attaches a clipboard image the page sees only as its text/html, the case WebKitGTK reports for a browser copy", async () => {
    const s = machine({ nativeClipboard: [png] });
    await open(s, NEW_TASK);
    const event = paste(field("Describe the task"), { types: ["text/html"] });
    await settled();
    expect(event.defaultPrevented).toBe(true);
    expect(calls(s, "native.clipboard_image")).toHaveLength(1);
    const chip = $(".composer .ws-att")!;
    expect(chip.textContent).toContain("clip.png");
    expect(chip.querySelector<HTMLImageElement>("img.ws-att-thumb")?.src).toBe(`data:image/png;base64,${png.data}`);
    $<HTMLElement>('[aria-label="Remove clip.png"]')!.click();
    expect($(".composer .ws-att")).toBeNull();
  });

  it("attaches an image found only in clipboard items", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    const file = new File(["png"], "", { type: "image/png" });
    paste(field("Describe the task"), { types: ["Files"], items: [{ kind: "file", type: "image/png", getAsFile: () => file }] });
    await settled();
    expect($(".composer .ws-att")?.textContent).toContain("pasted.png");
    expect(calls(s, "native.clipboard_image")).toHaveLength(0);
  });

  it("leaves a text paste alone", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    const event = paste(field("Describe the task"), { types: ["text/plain"], text: "plain words" });
    await settled();
    expect(event.defaultPrevented).toBe(false);
    expect(calls(s, "native.clipboard_image")).toHaveLength(0);
    expect($(".composer .ws-att")).toBeNull();
    expect(alertText()).toBe("");
  });

  it("attaches a large pasted text as a plain-text file, with its size, and leaves a note so the message can be sent", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    const long = "a line of a log\n".repeat(900);
    const event = paste(field("Describe the task"), { types: ["text/plain"], text: long });
    await settled();
    expect(event.defaultPrevented).toBe(true);
    const chip = $(".composer .ws-att")!;
    expect(chip.textContent).toContain("pasted-text-1.txt");
    expect(chip.querySelector(".ws-att-size")?.textContent).toBe("14 KB");
    expect(field("Describe the task").value).toBe("See the attached file pasted-text-1.txt.");
    // The file body is the pasted text, saved through the ordinary attachment upload, so the engine receives it as text.
    const upload = machineCalls(s, "product.attachment").find(p => p.action === "upload")!;
    const [saved] = upload.files as { name: string; mimeType: string; data: string }[];
    expect(saved.name).toBe("pasted-text-1.txt");
    expect(saved.mimeType).toBe("text/plain");
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(long);
    expect(alertText()).toBe("");
  });

  it("keeps exactly 4,000 code points inline and attaches the next character", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    const box = field("Describe the task"), boundary = "😀".repeat(4_000);
    expect(paste(box, { types: ["text/plain"], text: boundary }).defaultPrevented).toBe(false);
    const long = boundary + "\n";
    expect(paste(box, { types: ["text/plain"], text: long }).defaultPrevented).toBe(true);
    await settled();
    const [saved] = machineCalls(s, "product.attachment").find(p => p.action === "upload")!.files as typeof png[];
    expect(saved.name).toBe("pasted-text-1.txt");
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(long);
  });

  it("attaches text beyond the message limit without changing existing text", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    fill("Describe the task", "Existing text");
    const long = "x".repeat(500_001);
    const event = paste(field("Describe the task"), { types: ["text/plain"], text: long });
    await settled();
    expect(event.defaultPrevented).toBe(true);
    expect(field("Describe the task").value).toBe("Existing text");
    const upload = machineCalls(s, "product.attachment").find(p => p.action === "upload")!;
    const [saved] = upload.files as { name: string; mimeType: string; data: string }[];
    expect(saved.mimeType).toBe("text/plain");
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(long);
  });

  it("refuses a large paste when all attachment slots are occupied", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    pick(document, Array.from({ length: 8 }, (_, i) => new File(["x"], `file-${i}.txt`, { type: "text/plain" })));
    await settled();
    fill("Describe the task", "Existing text");
    const long = "x".repeat(PASTE_ATTACH_CHARS + 1) + "\r\n";
    const event = paste(field("Describe the task"), { types: ["text/plain"], text: long });
    await settled();
    expect(event.defaultPrevented).toBe(true);
    expect(field("Describe the task").value).toBe("Existing text" + long.replace(/\r\n/g, "\n"));
    expect(alertText()).toContain("all 8 attachment slots are occupied");
    expect(document.querySelectorAll(".composer .ws-att")).toHaveLength(8);
    expect([...document.querySelectorAll("button")].some(b => b.textContent?.includes("save the pasted text to this checkout"))).toBe(false);
    button("Save draft").click();
    await settled();
    expect(calls(s, "tasks.create")).toHaveLength(0);
    $<HTMLElement>('[aria-label="Remove file-0.txt"]')!.click();
    button("Save draft").click();
    await settled();
    expect(calls(s, "tasks.create")).toHaveLength(0);
    button("attach the pasted text").click();
    await settled();
    expect(field("Describe the task").value).toBe("Existing text");
    expect(document.querySelectorAll(".composer .ws-att")).toHaveLength(8);
    expect(document.querySelector(".composer .ws-atts")?.textContent).toContain("pasted-text-1.txt");
    const upload = machineCalls(s, "product.attachment").filter(p => p.action === "upload").at(-1)!;
    expect(Buffer.from((upload.files as typeof png[])[0].data, "base64").toString("utf8")).toBe(long);
  });

  it("keeps what is already written, numbers a second pasted file, and shows the text when the chip is opened", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    fill("Describe the task", "Find the failure in this log");
    const first = "first ".repeat(PASTE_ATTACH_CHARS), second = "second ".repeat(PASTE_ATTACH_CHARS);
    paste(field("Describe the task"), { types: ["text/plain"], text: first });
    await settled();
    paste(field("Describe the task"), { types: ["text/plain"], text: second });
    await settled();
    expect(field("Describe the task").value).toBe("Find the failure in this log");
    expect([...document.querySelectorAll(".composer .ws-att")].map(e => e.querySelector(".trunc")?.textContent)).toEqual(["pasted-text-1.txt", "pasted-text-2.txt"]);
    $<HTMLElement>('[aria-label="Open pasted-text-2.txt"]')!.click();
    await settled();
    const shown = $<HTMLElement>("dialog[open] .ws-attachment-text")!;
    expect(shown.textContent).toBe(second.slice(0, 20_000));
    expect($("dialog[open] .ws-attachment-note")?.textContent).toContain("first 20,000 characters");
    // Removing the chip removes the file; the field keeps its text.
    $<HTMLElement>("dialog[open] .ws-attachment-close")!.click();
    $<HTMLElement>('[aria-label="Remove pasted-text-1.txt"]')!.click();
    expect([...document.querySelectorAll(".composer .ws-att .trunc")].map(e => e.textContent)).toEqual(["pasted-text-2.txt"]);
  });

  it("leaves a short paste inline and reports when a large paste cannot be attached", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    const under = paste(field("Describe the task"), { types: ["text/plain"], text: "x".repeat(PASTE_ATTACH_CHARS) });
    const text = "é".repeat(MAX_ATTACHMENT_BYTES / 2) + "x";
    const huge = paste(field("Describe the task"), { types: ["text/plain"], text });
    await settled();
    expect(under.defaultPrevented).toBe(false);
    expect(huge.defaultPrevented).toBe(true);
    expect(field("Describe the task").value).toBe(text);
    expect(alertText()).toContain("4,194,305 bytes");
    expect(alertText()).toContain("4,194,304 bytes total");
    button("Save draft").click();
    await settled();
    expect(calls(s, "tasks.create")).toHaveLength(0);
    expect(field("Describe the task").value).toBe(text);
    expect($(".composer .ws-att")).toBeNull();
    dispose?.(); document.body.innerHTML = "";
    const off = machine({ attachments: false });
    await open(off, NEW_TASK);
    const refused = paste(field("Describe the task"), { types: ["text/plain"], text: "x".repeat(PASTE_ATTACH_CHARS * 2) });
    await settled();
    expect(refused.defaultPrevented).toBe(true);
    expect(field("Describe the task").value).toBe("x".repeat(PASTE_ATTACH_CHARS * 2));
    expect(alertText()).toContain("Attachments are not available");
    expect($(".composer .ws-att")).toBeNull();
  });

  it("takes a very long typed text whole: past the old 32,000 characters, shown as plain text without the Markdown layer", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    const long = `${"word ".repeat(40_000)}end`;
    expect(long.length).toBeGreaterThan(MIRROR_MAX_CHARS);
    fill("Describe the task", long);
    await settled();
    expect(field("Describe the task").value).toBe(long);
    expect($(".mc-field")?.hasAttribute("data-large")).toBe(true);
    expect($(".mc-field .mc-mirror")?.childElementCount).toBe(0);
    expect(alertText()).toBe("");
    // Shortened, the Markdown layer returns.
    fill("Describe the task", "short **text**");
    await settled();
    expect($(".mc-field")?.hasAttribute("data-large")).toBe(false);
    expect($(".mc-field .mc-mirror")?.childElementCount).toBeGreaterThan(0);
  });

  it("says so when a non-text paste has no image, and clears the message on the next good attach", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    paste(field("Describe the task"), { types: ["text/uri-list"] });
    await settled();
    expect(alertText()).toContain("no image to attach");
    pick($(".composer")!, [new File(["x"], "a.txt", { type: "text/plain" })]);
    await settled();
    expect(alertText()).toBe("");
    expect($(".composer .ws-att")?.textContent).toContain("a.txt");
  });

  it("shows a message instead of swallowing a paste or drop when attachments are off", async () => {
    const s = machine({ attachments: false, nativeClipboard: [png] });
    await open(s, NEW_TASK);
    paste(field("Describe the task"), { types: [] });
    await settled();
    expect(alertText()).toBe("Attachments are not available on this machine.");
    expect($(".composer .ws-att")).toBeNull();
  });

  it("does not swallow a drop silently either", async () => {
    const s = machine({ attachments: false });
    await open(s, NEW_TASK);
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: { files: [new File(["x"], "a.txt")], types: ["Files"] } });
    field("Describe the task").dispatchEvent(drop);
    await settled();
    expect(alertText()).toContain("not available");
  });
});

describe("invalid files", () => {
  it.each([
    ["too many", () => Array.from({ length: 9 }, (_, i) => new File(["x"], `f${i}.txt`)), "Attach at most 8 files."],
    ["too large", () => [new File([new Uint8Array(4 * 1024 * 1024 + 1)], "big.bin")], "Attachments must total 4 MiB or less."],
    ["a name that cannot be sent", () => [new File(["x"], "bad\u0007name.png", { type: "image/png" })], "Rename the file"],
    ["a type that is not recognized", () => [new File(["x"], "odd.bin", { type: "not a type" })], "its file type is not recognized"],
  ])("%s gets a clear message next to the form", async (_name, files, message) => {
    const s = machine();
    await open(s, NEW_TASK);
    pick($(".composer")!, files());
    await settled();
    expect(alertText($(".composer")!)).toContain(message);
    expect($(".composer .ws-att")).toBeNull();
  });

  it("a file that cannot be read says so", async () => {
    const read = vi.spyOn(FileReader.prototype, "readAsDataURL").mockImplementation(function (this: FileReader) { queueMicrotask(() => this.onerror?.(new ProgressEvent("error") as ProgressEvent<FileReader>)); });
    try {
      const s = machine();
      await open(s, NEW_TASK);
      pick($(".composer")!, [new File(["x"], "gone.txt", { type: "text/plain" })]);
      await settled();
      expect(alertText($(".composer")!)).toBe("“gone.txt” could not be read. Choose it again.");
      expect($(".composer .ws-att")).toBeNull();
    } finally { read.mockRestore(); }
  });
});

describe("the new task and new sprint forms", () => {
  it.each([
    [NEW_TASK, "Describe the task", "Save draft"],
    [NEW_SPRINT, "Describe the sprint", "Start planning"],
    [TASK, "Message", "Send message now"],
  ])("moves oversized typed text into a file at submission on %s", async (path, label, action) => {
    const s = machine();
    await open(s, path);
    const long = "x".repeat(MAX_TEXT_CHARACTERS) + "😀\n";
    fill(label, long);
    expect(field(label).value).toBe(long);
    expect(machineCalls(s, "product.attachment").filter(p => p.action === "upload")).toHaveLength(0);
    button(action).click();
    await settled();
    const [saved] = machineCalls(s, "product.attachment").find(p => p.action === "upload")!.files as typeof png[];
    expect(saved).toMatchObject({ name: "pasted-text-1.txt", mimeType: "text/plain" });
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(long);
    const sent = path === NEW_TASK ? (calls(s, "tasks.create")[0]?.message as { payload: Sent }).payload
      : path === NEW_SPRINT ? machineCalls(s, "product.sprint").find(p => p.action === "create")
      : calls(s, "executions.prompt")[0]?.message;
    expect(sent).toMatchObject({ [path === TASK ? "text" : "description"]: "See the attached file pasted-text-1.txt.", attachments: [refOf(saved)] });
  });

  it("sends a 32,001-character typed description intact without a file", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    const long = "x".repeat(32_001);
    fill("Describe the task", long);
    button("Save draft").click();
    await settled();
    expect(calls(s, "tasks.create")[0].message).toMatchObject({ payload: { description: long } });
    expect(machineCalls(s, "product.attachment").filter(p => p.action === "upload")).toHaveLength(0);
  });
  it("creates a task with what was pasted", async () => {
    const s = machine({ nativeClipboard: [png] });
    await open(s, NEW_TASK);
    fill("Describe the task", "Fix the login");
    paste(field("Describe the task"), { types: [] });
    await settled();
    button("Save draft").click();
    await settled();
    const sent = calls(s, "tasks.create")[0].message as { payload: { description: string; attachments: unknown[] } };
    expect(sent.payload).toMatchObject({ description: "Fix the login", attachments: [refOf(png)] });
    // The bytes crossed once, when the image was pasted; the command names the saved file.
    expect(JSON.stringify(sent)).not.toContain(png.data);
    expect(machineCalls(s, "product.attachment").filter(c => c.action === "upload")).toEqual([{ action: "upload", files: [png] }]);
  });

  it("creates a sprint with real files and no filename line in its description", async () => {
    const s = machine();
    await open(s, NEW_SPRINT);
    fill("Describe the sprint", "Plan the release");
    pick($(".composer")!, [new File(["bytes"], "brief.png", { type: "image/png" })]);
    await settled();
    expect($(".composer .ws-att")?.textContent).toContain("brief.png");
    button("Start planning").click();
    await settled();
    const created = machineCalls(s, "product.sprint").find(c => c.action === "create")!;
    expect(created.description).toBe("Plan the release");
    expect(created.attachments).toEqual([refOf({ name: "brief.png", mimeType: "image/png", data: btoa("bytes") })]);
    expect(String(created.description)).not.toContain("Attached:");
  });
});

describe("attachment overlay", () => {
  it("opens a draft chip, zooms with the wheel, bounds the drag, and closes with Escape or the corner button", async () => {
    const s = machine();
    await open(s, NEW_TASK);
    fill("Describe the task", "Keep this draft");
    pick($(".composer")!, [new File(["bytes"], "zoom.png", { type: "image/png" })]);
    await settled();
    const chip = button("Open zoom.png");
    chip.click();
    const overlay = $<HTMLDialogElement>("dialog.ws-attachment-overlay[open]")!;
    const stage = overlay.querySelector<HTMLElement>(".ws-attachment-stage")!;
    const img = overlay.querySelector("img")!;
    expect(overlay.getAttribute("aria-label")).toBe("Attachment: zoom.png");
    expect(img.alt).toBe("zoom.png");
    expect(document.activeElement).toBe(button("Close attachment"));
    expect(img.style.transform).toBe("translate(0px, 0px) scale(1)");
    for (const el of [stage, img]) Object.defineProperties(el, { clientWidth: { value: 400 }, clientHeight: { value: 300 } });
    const wheel = (deltaY: number) => stage.dispatchEvent(new WheelEvent("wheel", { deltaY, cancelable: true }));
    expect(wheel(-400)).toBe(false);
    expect(stage.hasAttribute("data-zoomed")).toBe(true);
    expect(Number(img.style.transform.match(/scale\(([^)]+)\)/)?.[1])).toBeGreaterThan(1);
    const pointer = (name: string, x: number, id = 1) => stage.dispatchEvent(new PointerEvent(name, { button: 0, pointerId: id, clientX: x }));
    pointer("pointerdown", 0);
    pointer("pointermove", 900, 2);
    expect(img.style.transform).toMatch(/^translate\(0px/);
    pointer("pointermove", 900);
    const x = Number(img.style.transform.match(/^translate\(([^p]+)px/)?.[1]);
    expect(x).toBeCloseTo((400 * Math.E - 400) / 2, 5);
    pointer("pointerup", 900);
    pointer("pointermove", 0);
    expect(img.style.transform).toContain(`translate(${x}px,`);
    expect(wheel(400)).toBe(false);
    expect(img.style.transform).toBe("translate(0px, 0px) scale(1)");
    button("Zoom in").click();
    expect(stage.hasAttribute("data-zoomed")).toBe(true);
    button("Reset zoom").click();
    expect(stage.hasAttribute("data-zoomed")).toBe(false);
    button("Close attachment").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    expect($(".ws-attachment-overlay")).toBeNull();
    expect(document.activeElement).toBe(chip);
    expect(field("Describe the task").value).toBe("Keep this draft");
    chip.click();
    button("Close attachment").click();
    expect($(".ws-attachment-overlay")).toBeNull();
    expect(button("Remove zoom.png")).toBeTruthy();
  });

  it("opens an attachment above a saved task edit without dismissing it or losing its draft", async () => {
    await open(machine({ started: false, saved: [png] }), TASK);
    button("Task actions").click();
    $<HTMLButtonElement>('[data-task-action="edit"]')!.click();
    await settled();
    const edit = $<HTMLDialogElement>('dialog[data-dialog="Edit task"][open]')!;
    expect(edit).not.toBeNull();
    fill("Task description", "Unsaved edit");
    const chip = edit.querySelector<HTMLButtonElement>('[aria-label="Open clip.png"]')!;
    chip.click();
    expect($(".ws-attachment-overlay[open] img")).not.toBeNull();
    button("Close attachment").click();
    expect(edit.open).toBe(true);
    expect(document.activeElement).toBe(chip);
    expect(field("Task description").value).toBe("Unsaved edit");
  });

  it("moves an oversized saved-task edit into a file when saving", async () => {
    const s = machine({ started: false });
    await open(s, TASK);
    button("Task actions").click();
    $<HTMLButtonElement>('[data-task-action="edit"]')!.click();
    await settled();
    const value = "x".repeat(MAX_TEXT_CHARACTERS) + "\n😀";
    fill("Task description", value);
    button("Save changes").click();
    await settled();
    const [saved] = machineCalls(s, "product.attachment").find(p => p.action === "upload")!.files as typeof png[];
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(value);
    expect(machineCalls(s, "product.task").find(c => c.action === "edit")).toMatchObject({
      payload: { description: "See the attached file pasted-text-1.txt.", attachments: [refOf(saved)] },
    });
  });

  it("does not render non-raster attachments, but still offers an explicit save", async () => {
    const svg = { ...png, name: "markup.svg", mimeType: "image/svg+xml" };
    const s = machine({ started: false, saved: [svg] });
    await open(s, TASK);
    button("Open markup.svg").click();
    const overlay = $(".ws-attachment-overlay[open]")!;
    expect(overlay.querySelector("img")).toBeNull();
    expect(overlay.textContent).toContain("There is no preview");
    button("Save a copy").click();
    await settled();
    expect(calls(s, "native.save_attachment")).toHaveLength(1);
  });
});

describe("after sending", () => {
  it("opens a saved task's file and saves a copy through the desktop", async () => {
    const s = machine({ started: false, saved: [png] });
    await open(s, TASK);
    const open_ = $<HTMLButtonElement>('.brief [aria-label="Open clip.png"]')!;
    expect(open_).not.toBeNull();
    open_.click();
    await settled();
    expect($<HTMLImageElement>("dialog[open] img.ws-att-big")?.src).toBe(`data:image/png;base64,${png.data}`);
    button("Save a copy").click();
    await settled();
    expect(calls(s, "native.save_attachment")[0].message).toEqual({ name: "clip.png", data: png.data });
    expect($("dialog[open]")?.textContent).toContain("Saved to /home/owner/clip.png.");
  });

  it("keeps a sent message's files where the conversation can open them again", async () => {
    const s = machine();
    await open(s, TASK);
    fill("Message", "See this");
    pick($(".dock")!, [new File(["bytes"], "shot.png", { type: "image/png" })]);
    await settled();
    button("Send message now").click();
    await settled();
    expect(calls(s, "executions.prompt")[0].message).toMatchObject({ text: "See this", attachments: [{ name: "shot.png" }] });
    expect(machineCalls(s, "product.message").find(c => c.action === "add")?.message).toMatchObject({ delivery: "recorded", text: "See this", attachments: [{ name: "shot.png" }] });
  });

  it("a message's saved file opens in the feed; a bare name stays plain", async () => {
    const message = (id: string, text: string, attachments: Message["attachments"]): Partial<Message> => ({ id, taskId: "task-1", workerId: null, text, mode: "queue", delivery: "recorded", at: 1, deliveredAt: null, failure: null, attachments });
    const s = machine({ product: { messages: [message("m1", "with bytes", [png]), message("m2", "name only", ["worker-note.txt"])] } });
    await open(s, TASK);
    expect($<HTMLButtonElement>('.mine [aria-label="Open clip.png"]')).not.toBeNull();
    expect([...document.querySelectorAll(".mine .ws-att")].some(el => el.textContent?.includes("worker-note.txt"))).toBe(true);
    expect($('.mine [aria-label="Open worker-note.txt"]')).toBeNull();
    // A name with no kept bytes is not offered as a file: pressing it says why it cannot open.
    const bare = $<HTMLElement>('.mine [aria-label="worker-note.txt, name only"]')!;
    expect(bare.getAttribute("aria-disabled")).toBe("true");
    expect(bare.dataset.why).toContain("Only the name");
    expect(bare.classList.contains("ws-att-open")).toBe(false);
  });

  it("a saved file is drawn from its reference alone and its bytes are read only when it is opened", async () => {
    const saved = { name: "shot.png", mimeType: "image/png", data: btoa("saved screenshot") };
    const ref = refOf(saved);
    const s = machine({ product: { messages: [{ id: "m1", taskId: "task-1", workerId: null, text: "see this", mode: "queue", delivery: "recorded", at: 1, deliveredAt: null, failure: null, attachments: [ref] }] } });
    s.bodies.set(ref.sha256, saved.data);
    await open(s, TASK);
    const chip = $<HTMLButtonElement>('.mine [aria-label="Open shot.png"]')!;
    expect(chip).not.toBeNull();
    // No thumbnail and no read: the board and the chip carry the name, type, size and digest only.
    expect(chip.querySelector("img")).toBeNull();
    expect(machineCalls(s, "product.attachment")).toEqual([]);
    chip.click();
    await settled();
    expect(machineCalls(s, "product.attachment")).toEqual([{ action: "read", sha256: ref.sha256 }]);
    expect($<HTMLImageElement>("dialog[open] img.ws-att-big")?.src).toBe(`data:image/png;base64,${saved.data}`);
  });

  it("a queued message saved as a reference is sent by reference, with no bytes on the wire", async () => {
    const saved = { name: "q.png", mimeType: "image/png", data: btoa("queued bytes") };
    const ref = refOf(saved);
    const s = machine({ product: { messages: [{ id: "q1", taskId: "task-1", workerId: null, text: "queued", mode: "queue", delivery: "queued", at: 1, deliveredAt: null, failure: null, attachments: [ref] }] } });
    await open(s, TASK);
    button("Send now").click();
    await settled();
    const prompt = calls(s, "executions.prompt")[0]?.message;
    expect(prompt).toMatchObject({ text: "queued", attachments: [ref] });
    expect(JSON.stringify(prompt)).not.toContain(saved.data);
    expect(machineCalls(s, "product.attachment")).toEqual([]);
  });

  it("a queued message shows no files in its row, and Send now sends them and leaves them openable in the conversation", async () => {
    const s = machine();
    await open(s, TASK);
    fill("Message", "Сообщение в очереди с картинкой");
    pick($(".dock")!, [new File(["bytes"], "clipboard.png", { type: "image/png" })]);
    await settled();
    button("Queue").click();
    button("Queue message").click();
    await settled();
    const row = $(".queue .qrow")!;
    expect(row.textContent).toContain("Сообщение в очереди с картинкой");
    expect(row.querySelector(".ws-att, .ws-atts")).toBeNull();
    expect(row.textContent).not.toContain("clipboard.png");
    expect(machineCalls(s, "product.message").find(c => c.action === "add")?.message).toMatchObject({ delivery: "queued", attachments: [{ name: "clipboard.png" }] });
    button("Send now").click();
    await settled();
    expect(calls(s, "executions.prompt")[0].message).toMatchObject({ text: "Сообщение в очереди с картинкой", attachments: [refOf({ name: "clipboard.png", mimeType: "image/png", data: btoa("bytes") })] });
    expect($(".queue")).toBeNull();
    const opener = $<HTMLButtonElement>('.mine [aria-label="Open clipboard.png"]')!;
    expect(opener).not.toBeNull();
    opener.click();
    await settled();
    expect($<HTMLImageElement>("dialog[open] img.ws-att-big")?.src).toBe(`data:image/png;base64,${btoa("bytes")}`);
  });

  it("a file in the conversation is a real button the keyboard reaches and presses", async () => {
    const s = machine({ product: { messages: [{ id: "m1", taskId: "task-1", workerId: null, text: "with bytes", mode: "queue", delivery: "recorded", at: 1, deliveredAt: null, failure: null, attachments: [png] }] } });
    await open(s, TASK);
    const opener = $<HTMLButtonElement>('.mine [aria-label="Open clip.png"]')!;
    // A native button: Enter and Space press it as a click does, so the open is the same press.
    expect(opener.tagName).toBe("BUTTON");
    expect(opener.disabled).toBe(false);
    expect(opener.tabIndex).toBe(0);
    expect(opener.getAttribute("aria-disabled")).toBeNull();
    opener.focus();
    expect(document.activeElement).toBe(opener);
    opener.click();
    await settled();
    expect($<HTMLImageElement>("dialog[open] img.ws-att-big")?.src).toBe(`data:image/png;base64,${png.data}`);
  });

  it("does not fail a delivered message when the copy could not be kept", async () => {
    const s = machine();
    const answer = s.answers["machine.call"]!;
    s.answers["machine.call"] = message => (message as { op: string }).op === "product.message" ? { ok: false, code: "queue_full", message: "full" } : answer(message);
    await open(s, TASK);
    fill("Message", "See this");
    pick($(".dock")!, [new File(["bytes"], "shot.png", { type: "image/png" })]);
    await settled();
    button("Send message now").click();
    await settled();
    expect(calls(s, "executions.prompt")).toHaveLength(1);
    expect(field("Message").value).toBe("");
  });

  it("stops a working planner from the empty planning composer, and the field's text makes it the plane again", async () => {
    const s = machine({ product: { sprints: [{ id: "sp", projectId: "p", description: "Plan", title: "S", planning: "planning", runMode: "manual", targetBranch: null, conversation: [], plan: null, materializedVersion: null, taskIds: [], queueState: "idle", pauseReason: null }] } });
    await open(s, `/m/${LOCAL_MACHINE_ID}/p/p/s/sp/planning`);
    const last = () => [...document.querySelector(".sp-conv .dock .c-bar")!.querySelectorAll("button")].at(-1)!;
    expect(last().getAttribute("aria-label")).toBe("Stop");
    fill("Message the planner", "Use this too");
    await settled();
    expect(last().getAttribute("aria-label")).toBe("Send to the planner");
    fill("Message the planner", "");
    await settled();
    last().click();
    await settled();
    expect(machineCalls(s, "product.sprint").find(c => c.action === "patch")).toMatchObject({ patch: { planning: "cancelled" } });
  });

  it("lists a sprint's files on its page, and they open", async () => {
    const s = machine({ product: { sprints: [{ id: "sp", projectId: "p", description: "Plan", attachments: [png], title: "S", planning: "planning", runMode: "manual", targetBranch: null, conversation: [], plan: null, materializedVersion: null, taskIds: [], queueState: "idle", pauseReason: null }] } });
    await open(s, `/m/${LOCAL_MACHINE_ID}/p/p/s/sp/planning`);
    expect($('.brief [aria-label="Open clip.png"]')).not.toBeNull();
    fill("Message the planner", "Use this too");
    pick($(".dock")!, [new File(["bytes"], "more.txt", { type: "text/plain" })]);
    await settled();
    expect($(".dock .composer .ws-att")?.textContent).toContain("more.txt");
    button("Send to the planner"); // Present before sending: the form takes attachments.
    expect($('[aria-label="Send to the planner"]')).not.toBeNull();
  });
});

describe("every message form sends its files", () => {
  it("moves oversized typed answer text to a file without losing the chosen option", async () => {
    const s = machine({ decisions: [wireDecision({ prompt: "Which build?", options: [{ optionId: "o", label: "Nightly" }] })] });
    await open(s, TASK);
    optionOf("Nightly").click();
    const value = " " + "x".repeat(MAX_TEXT_CHARACTERS) + "\n😀 ";
    fill("Your answer", value);
    button("Send answer").click();
    await settled();
    const [saved] = machineCalls(s, "product.attachment").find(p => p.action === "upload")!.files as typeof png[];
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(value);
    expect(calls(s, "decisions.answer")[0].message).toMatchObject({ payload: { answers: [
      { optionId: "o", text: "Nightly\n\nSee the attached file pasted-text-1.txt.", attachments: [refOf(saved)] },
    ] } });
  });

  it("a task question's free-form answer, over several lines, carries its files", async () => {
    const s = machine({ decisions: [wireDecision({ prompt: "Which build?" })] });
    await open(s, TASK);
    // The answer composer sits in the question itself; no separate Other answer step opens it.
    fill("Your answer", "Use the nightly\nand keep the logs");
    pick($(".dc-answer")!, [new File(["bytes"], "log.txt", { type: "text/plain" })]);
    await settled();
    expect($(".dc-answer .ws-att")?.textContent).toContain("log.txt");
    button("Send answer").click();
    await settled();
    const sent = calls(s, "decisions.answer")[0].message as { payload: { answers: unknown[] } };
    expect(sent.payload.answers[0]).toMatchObject({ text: "Use the nightly\nand keep the logs", attachments: [refOf({ name: "log.txt", mimeType: "text/plain", data: btoa("bytes") })] });
  });

  it("a typed answer with semicolons reaches the machine whole, not cut at the first one", async () => {
    const s = machine({ decisions: [wireDecision({ prompt: "How to continue?" })] });
    await open(s, TASK);
    const typed = "Retry in this task: replan with the same four changes (outcomes as in my original description) and run a new worker; then verify; keep going";
    fill("Your answer", typed);
    button("Send answer").click();
    await settled();
    const sent = calls(s, "decisions.answer")[0].message as { payload: { answers: { text: string }[] } };
    expect(sent.payload.answers[0].text).toBe(typed);
  });

  it("a chosen option, the owner's own words and the files go together as one answer", async () => {
    const s = machine({ decisions: [wireDecision({ prompt: "Which build?", options: [{ optionId: "o", label: "Nightly" }, { optionId: "o2", label: "Stable" }] })] });
    await open(s, TASK);
    optionOf("Nightly").click();
    fill("Your answer", "and keep the logs");
    pick($(".dc-answer")!, [new File(["bytes"], "log.txt", { type: "text/plain" })]);
    await settled();
    // Writing does not clear the chosen option, and choosing does not clear the words.
    expect(optionOf("Nightly").getAttribute("aria-checked")).toBe("true");
    expect(field("Your answer").value).toBe("and keep the logs");
    button("Send answer").click();
    await settled();
    const sent = calls(s, "decisions.answer")[0].message as { payload: { answers: unknown[] } };
    expect(sent.payload.answers[0]).toMatchObject({ optionId: "o", text: "Nightly\n\nand keep the logs", attachments: [refOf({ name: "log.txt", mimeType: "text/plain", data: btoa("bytes") })] });
    // The settled card reads the option, the words and the file.
    expect($(".qa-a")?.textContent).toContain("Nightly");
    expect($(".qa-a")?.textContent).toContain("and keep the logs");
    expect($('.qa-a [aria-label="Open log.txt"]')).not.toBeNull();
  });

  it("an option alone still carries its files", async () => {
    const s = machine({ decisions: [wireDecision({ prompt: "Which build?", options: [{ optionId: "o", label: "Nightly" }] })] });
    await open(s, TASK);
    optionOf("Nightly").click();
    pick($(".dc-answer")!, [new File(["bytes"], "log.txt", { type: "text/plain" })]);
    await settled();
    button("Send answer").click();
    await settled();
    const sent = calls(s, "decisions.answer")[0].message as { payload: { answers: unknown[] } };
    expect(sent.payload.answers[0]).toMatchObject({ optionId: "o", text: "Nightly", attachments: [{ name: "log.txt" }] });
  });

  it("each answer of a batch carries its own option, words and files", async () => {
    const batch = { batchId: "b", kind: "question_batch" };
    const s = machine({ decisions: [
      wireDecision({ ...batch, decisionId: "d1", questionId: "q1", prompt: "Which build?", options: [{ optionId: "o1", label: "Nightly" }] }),
      wireDecision({ ...batch, decisionId: "d2", questionId: "q2", prompt: "Which branch?", options: [{ optionId: "o2", label: "Main" }] }),
    ] });
    await open(s, TASK);
    optionOf("Nightly").click();
    fill("Your answer to question 1", "with logs");
    pick(field("Your answer to question 1").closest(".dc-answer")!, [new File(["a"], "a.txt", { type: "text/plain" })]);
    optionOf("Main").click();
    pick(field("Your answer to question 2").closest(".dc-answer")!, [new File(["b"], "b.txt", { type: "text/plain" })]);
    await settled();
    button("Send answers").click();
    await settled();
    const sent = calls(s, "decisions.answer")[0].message as { payload: { answers: unknown[] } };
    expect(sent.payload.answers).toMatchObject([
      { decisionId: "d1", optionId: "o1", text: "Nightly\n\nwith logs", attachments: [{ name: "a.txt" }] },
      { decisionId: "d2", optionId: "o2", text: "Main", attachments: [{ name: "b.txt" }] },
    ]);
  });

  it("a question whose options act by themselves keeps an option and written words apart", async () => {
    const s = machine({ decisions: [wireDecision({ prompt: "Stopped. Next?", optionsOnly: true, options: [{ optionId: "o", label: "Continue" }] })] });
    await open(s, TASK);
    optionOf("Continue").click();
    fill("Your answer", "wait for me");
    await settled();
    expect(optionOf("Continue").getAttribute("aria-checked")).toBe("false");
    optionOf("Continue").click();
    await settled();
    expect(field("Your answer").value).toBe("");
  });

  it("a settled answer shows its files after the history is read again", async () => {
    const ref = refOf({ name: "shot.png", mimeType: "image/png", data: btoa("png") });
    const s = machine({ decisions: [wireDecision({ prompt: "Which build?", status: "answered", allowedOperations: [], answerText: "Nightly\n\nsee the shot", answeredAt: "2026-11-09T00:00:00Z", answerAttachments: [ref] })] });
    await open(s, TASK);
    expect($(".qa-q")?.textContent).toContain("Which build?");
    expect($(".qa-a")?.textContent).toContain("see the shot");
    expect($('.qa-a [aria-label="Open shot.png"]')).not.toBeNull();
  });

  it("a planning answer keeps a chosen option, the owner's words and the files together", async () => {
    const sprint = { id: "sp", projectId: "p", description: "Plan", title: "S", planning: "question", runMode: "manual", targetBranch: null, conversation: [{ kind: "question", text: "Which area first?", options: ["UI", "API"], at: 1 }], plan: null, materializedVersion: null, taskIds: [], queueState: "idle", pauseReason: null };
    const s = machine({ product: { sprints: [sprint] } });
    await open(s, `/m/${LOCAL_MACHINE_ID}/p/p/s/sp/planning`);
    optionOf("API").click();
    fill("Your answer", "start with auth");
    pick($(".dc-answer")!, [new File(["a"], "api.png", { type: "image/png" })]);
    await settled();
    button("Send answer").click();
    await settled();
    const note = machineCalls(s, "product.sprint").find(c => c.action === "note");
    expect(note).toMatchObject({ kind: "answer", text: "API\n\nstart with auth", attachments: [{ name: "api.png" }] });
  });

  it("a planning answer and a message to the planner carry their files", async () => {
    const sprint = { id: "sp", projectId: "p", description: "Plan", title: "S", planning: "question", runMode: "manual", targetBranch: null, conversation: [{ kind: "question", text: "Which area first?", options: ["UI"], at: 1 }], plan: null, materializedVersion: null, taskIds: [], queueState: "idle", pauseReason: null };
    const s = machine({ product: { sprints: [sprint] } });
    await open(s, `/m/${LOCAL_MACHINE_ID}/p/p/s/sp/planning`);
    fill("Your answer", "Start with the API");
    pick($(".dc-answer")!, [new File(["a"], "api.png", { type: "image/png" })]);
    await settled();
    button("Send answer").click();
    await settled();
    const notes = () => machineCalls(s, "product.sprint").filter(c => c.action === "note");
    expect(notes()[0]).toMatchObject({ kind: "answer", text: "Start with the API", attachments: [{ name: "api.png", sha256: refOf({ name: "api.png", mimeType: "image/png", data: btoa("a") }).sha256 }] });
    fill("Message the planner", "And this");
    pick($(".dock")!, [new File(["b"], "more.txt", { type: "text/plain" })]);
    await settled();
    $<HTMLElement>('[aria-label="Send to the planner"]')!.click();
    await settled();
    expect(notes().at(-1)).toMatchObject({ kind: "message", text: "And this", attachments: [{ name: "more.txt", sha256: refOf({ name: "more.txt", mimeType: "text/plain", data: btoa("b") }).sha256 }] });
    expect($(".dock .composer .ws-att")).toBeNull();
  });

  it("a capable worker route receives the exact large paste as an attachment", async () => {
    const worker = { id: "w1", taskId: "task-1", executionId: "e", role: "Builder", status: "working", lane: "execution", goal: "Build", now: null, waitsFor: null, scope: [], route: null, attempt: null, elapsedMs: null, runningSince: null, context: null, usage: null, activity: [], result: null };
    const s = machine({ workers: [worker] });
    await open(s, `${TASK}/workers/w1`);
    const value = "é".repeat(PASTE_ATTACH_CHARS + 1) + "\r\n";
    expect(paste(field("Message Builder"), { types: ["text/plain"], text: value }).defaultPrevented).toBe(true);
    await settled();
    const [saved] = machineCalls(s, "product.attachment").find(p => p.action === "upload")!.files as typeof png[];
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(value);
    button("Send to Builder").click();
    await settled();
    expect(calls(s, "executions.control").map(c => c.message)).toContainEqual(expect.objectContaining({ action: "worker_message", workerId: "w1", attachments: [refOf(saved)] }));
  });

  it("keeps a native worker's large paste, then moves it to the task composer only on request", async () => {
    const worker: Worker = { id: "w1", taskId: "t", executionId: "e", role: "Builder", status: "working", lane: "execution", goal: "Build", now: null, waitsFor: null, scope: [], route: null, attempt: null, elapsedMs: null, runningSince: null, context: null, usage: null, activity: [], result: null };
    const state = withTask(emptyWorkspace(), "Live");
    state.machines[0].connection = "connected";
    Object.assign(state.tasks[0], { status: "working", process: "live", executionId: "e" });
    state.workers = [worker]; state.sessions = [emptySession("t")];
    const s = scriptedPort({ capabilities: { everything: false, operations: ["workspace.attachments", "workspace.worker_messages", "workspace.send_message"] } });
    history.replaceState(null, "", `/m/${LOCAL_MACHINE_ID}/t/t/workers/w1`);
    dispose = render(() => <Workspace port={s.port} />, document.body.appendChild(document.createElement("div")));
    await settled(); s.emit(projection("1", state)); await settled();
    const short = "short inline message";
    fill("Message Builder", short);
    button("Send to Builder").click();
    await settled();
    expect(s.commands.map(c => c.payload)).toContainEqual(expect.objectContaining({ type: "send_message", workerId: "w1", text: short, attachments: [] }));
    const value = "é".repeat(PASTE_ATTACH_CHARS + 1);
    expect(paste(field("Message Builder"), { types: ["text/plain"], text: value }).defaultPrevented).toBe(true);
    expect(field("Message Builder").value).toBe(value);
    button("Send to Builder").click();
    await settled();
    expect(s.commands).toHaveLength(1);
    button("Move text to task message").click();
    await settled();
    expect($('[aria-label="Task composer"] .ws-att')?.textContent).toContain("pasted-text-1.txt");
    expect(s.commands).toHaveLength(1);
    button("Send message now").click();
    await settled();
    const sent = s.commands[1]?.payload as Extract<WorkspaceCommand, { type: "send_message" }>;
    expect(sent).toMatchObject({ type: "send_message", taskId: "t", text: "See the attached file pasted-text-1.txt." });
    expect(sent.workerId).toBeUndefined();
    const [saved] = sent.attachments as typeof png[];
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(value);
  });

  it("a message to one worker carries its files", async () => {
    const worker = { id: "w1", taskId: "task-1", executionId: "e", role: "Builder", status: "working", lane: "execution", goal: "Build", now: null, waitsFor: null, scope: [], route: null, attempt: null, elapsedMs: null, runningSince: null, context: null, usage: null, activity: [], result: null };
    const s = machine({ workers: [worker] });
    await open(s, `${TASK}/workers/w1`);
    fill("Message Builder", "Check the log");
    pick(field("Message Builder").closest(".composer")!, [new File(["l"], "w.png", { type: "image/png" })]);
    await settled();
    $<HTMLElement>('[aria-label="Send to Builder"]')!.click();
    await settled();
    const sent = [...calls(s, "executions.control"), ...calls(s, "executions.prompt")].map(c => c.message as { attachments?: { name: string }[] });
    expect(sent.some(m => m.attachments?.[0]?.name === "w.png")).toBe(true);
  });
});

describe("dialogs and comments", () => {
  function mount(options: { conflict?: boolean; status?: Task["status"]; messages?: Message[]; comments?: ReviewComment[]; composer?: boolean; resultQuestion?: boolean } = {}) {
    const state = emptyWorkspace(), cap = { everything: true, operations: [] };
    state.machines[0].connection = "connected";
    state.projects.push({ id: "p", machineId: state.machines[0].id, name: "Project", repository: "/p", openBranch: "dev", defaultBranch: "main" });
    state.messages.push(...(options.messages ?? []));
    state.tasks.push({ ...draftTask(), workspaceDigest: "d", status: options.status ?? "review", ...(options.conflict ? { executionId: "e", conflict: "conflict", merge: stoppedMerge() } : {}), checkout: { kind: "main", branch: "dev" }, result: { version: 1, digest: "d", summary: "R", checks: [], acceptanceAvailable: true, at: null, warnings: [] } as never });
    const script = scriptedPort({ capabilities: cap });
    let openDialog!: (d: WsDialog) => void;
    const root = document.createElement("div"); document.body.append(root);
    dispose = render(() => {
      const store = createWorkspaceStore(script.port, { initial: { state, version: "1", capabilities: cap } });
      const [dialog, setDialog] = createSignal<WsDialog | null>(null);
      const ws = { store, dialog, open: setDialog, closeDialog: () => setDialog(null), run: store.dispatch,
        ok(command: Parameters<Ws["ok"]>[0], then: Parameters<Ws["ok"]>[1]) { void store.dispatch(command).then(r => { if (r.ok) then(r); }); },
        busy: <T,>(work: Promise<T>) => work, needs: () => ({}), gate: () => undefined, can: () => true,
        machine: () => store.state().machines[0], settings: createSettingsState(), t: (key: keyof typeof COPY) => COPY[key], route: () => null, newId: () => "new", go: vi.fn(),
        drafts: new Map<string, string>(), stopTask: vi.fn(),
      } as unknown as Ws;
      openDialog = setDialog;
      return <WsContext.Provider value={ws}><ReviewDialogs /><div id="diff"><Diff file={{ path: "a.ts", hunks: [{ header: "@@", lines: [{ kind: "add", old: null, new: 1, text: "x" }] }] } as never} layout="unified" taskId="t" comments={options.comments ?? []} /></div>
        {options.composer ? <div class="dock"><Composer model={() => sessionModel(store.index(), "t")!} resultQuestion={options.resultQuestion} /></div> : null}</WsContext.Provider>;
    }, root);
    return { script, open: (d: WsDialog) => openDialog(d) };
  }
  const commandOf = (script: ReturnType<typeof scriptedPort>, type: WorkspaceCommand["type"]) => script.commands.map(c => c.payload as WorkspaceCommand).find(c => c.type === type) as unknown as { attachments?: { name: string }[] };

  it.each(["request_changes", "add_comment"] as const)("moves oversized typed text into a file on %s", async kind => {
    const h = mount();
    if (kind === "request_changes") h.open({ kind: "changes", taskId: "t" });
    else $<HTMLElement>('[aria-label="Comment on line 1"]')!.click();
    await settled();
    const value = "x".repeat(MAX_TEXT_CHARACTERS) + "\n😀";
    fill(kind === "request_changes" ? "What should change" : "Comment", value);
    button(kind === "request_changes" ? "Send and reopen" : "Save comment").click();
    await settled();
    const command = commandOf(h.script, kind);
    expect(command).toMatchObject({ text: "See the attached file pasted-text-1.txt.", attachments: [{ name: "pasted-text-1.txt", mimeType: "text/plain" }] });
    const [saved] = command.attachments as typeof png[];
    expect(Buffer.from(saved.data, "base64").toString("utf8")).toBe(value);
  });

  it("request changes sends its files", async () => {
    const h = mount();
    h.open({ kind: "changes", taskId: "t" });
    const dlg = $("dialog[open]")!;
    const box = dlg.querySelector<HTMLTextAreaElement>("textarea")!;
    box.value = "Fix this"; box.dispatchEvent(new Event("input", { bubbles: true }));
    pick(dlg, [new File(["bytes"], "fix.png", { type: "image/png" })]);
    await settled();
    expect(dlg.querySelector(".ws-att")?.textContent).toContain("fix.png");
    button("Send and reopen").click();
    await settled();
    expect(commandOf(h.script, "request_changes").attachments?.map(a => a.name)).toEqual(["fix.png"]);
  });

  it("a diff comment attaches and saves its file", async () => {
    const h = mount();
    $<HTMLElement>('[aria-label="Comment on line 1"]')!.click();
    await settled();
    const form = $(".cmt")!;
    const box = form.querySelector<HTMLTextAreaElement>("textarea")!;
    box.value = "Look here"; box.dispatchEvent(new Event("input", { bubbles: true }));
    paste(box, { types: ["Files"], files: [new File(["bytes"], "note.png", { type: "image/png" })] });
    await settled();
    expect(form.querySelector(".ws-att")?.textContent).toContain("note.png");
    button("Save comment").click();
    await settled();
    expect(commandOf(h.script, "add_comment").attachments?.map(a => a.name)).toEqual(["note.png"]);
  });

  it("conflict guidance sends its files with the saved conflict identity", async () => {
    const h = mount({ conflict: true });
    h.open({ kind: "cortex", taskId: "t" });
    const dlg = $("dialog[open]")!;
    const box = dlg.querySelector<HTMLTextAreaElement>("textarea")!;
    box.value = "Keep the tz argument"; box.dispatchEvent(new Event("input", { bubbles: true }));
    paste(box, { types: ["Files"], files: [new File(["bytes"], "both.png", { type: "image/png" })] });
    await settled();
    expect(dlg.querySelector(".ws-att")?.textContent).toContain("both.png");
    [...dlg.querySelectorAll<HTMLButtonElement>("button")].find(b => b.textContent?.trim() === "Hand to the app")!.click();
    await settled();
    expect(commandOf(h.script, "resolve_with_cortex")).toMatchObject({ conflictId: "mc_1", guidance: "Keep the tz argument", attachments: [{ name: "both.png" }] });
  });

  it("editing a diff comment keeps, removes and adds files", async () => {
    const old = { name: "old.txt", mimeType: "text/plain", data: btoa("old") };
    const h = mount({ comments: [{ id: "c1", path: "a.ts", line: 1, text: "Look", sent: false, attachments: [png, old] } as never] });
    expect($('.cmt [aria-label="Open clip.png"]')).not.toBeNull();
    button("Edit").click();
    await settled();
    $<HTMLElement>('.cmt [aria-label="Remove old.txt"]')!.click();
    pick($(".cmt")!, [new File(["n"], "new.png", { type: "image/png" })]);
    await settled();
    button("Save comment").click();
    await settled();
    expect(commandOf(h.script, "edit_comment").attachments?.map(a => a.name)).toEqual(["clip.png", "new.png"]);
  });

  const dock = () => $(".dock")!;
  const typeAndAttach = async (name: string) => {
    fill("Message", "See this");
    pick(dock(), [new File(["bytes"], name, { type: "image/png" })]);
    await settled();
    expect(dock().querySelector(".composer .ws-att")?.textContent).toContain(name);
  };

  it("the review discussion sends its files with the change request", async () => {
    const h = mount({ composer: true, resultQuestion: true });
    fill("Ask about result v1", "See this");
    pick(dock(), [new File(["bytes"], "review.png", { type: "image/png" })]);
    await settled();
    expect($<HTMLElement>('.dock button[aria-label="Ask about result v1"]')!.getAttribute("aria-disabled")).toBe("true");
    expect(h.script.commands).toHaveLength(0);
    dock().querySelectorAll<HTMLButtonElement>("button").forEach(b => { if (b.textContent === "Request changes…") b.click(); });
    await settled();
    expect($('dialog[open] .ws-att')?.textContent).toContain("review.png");
    $<HTMLElement>('dialog[open] button[aria-label="Send and reopen"]')!.click();
    await settled();
    expect(commandOf(h.script, "request_changes")).toMatchObject({ text: "See this", attachments: [{ name: "review.png" }] });
  });

  it("resuming a paused task sends its files", async () => {
    const h = mount({ status: "paused", composer: true });
    await typeAndAttach("resume.png");
    button("Send and resume").click();
    await settled();
    expect(commandOf(h.script, "send_message")).toMatchObject({ text: "See this", resume: true, attachments: [{ name: "resume.png" }] });
  });

  it("queueing a message keeps its files", async () => {
    const h = mount({ status: "working", composer: true });
    await typeAndAttach("later.png");
    // Queue is a visible delivery choice; the plane then names what it does.
    button("Queue").click();
    button("Queue message").click();
    await settled();
    expect(commandOf(h.script, "send_message")).toMatchObject({ mode: "queue", attachments: [{ name: "later.png" }] });
  });

  it("editing a queued message brings its files back, and they go with it", async () => {
    const queued = { id: "q1", taskId: "t", workerId: null, text: "Queued text", mode: "queue", delivery: "queued", at: 1, deliveredAt: null, failure: null, attachments: [png] } as Message;
    const h = mount({ status: "working", composer: true, messages: [queued] });
    // The row holds only the text and its controls; the file shows again once the message is opened in Edit.
    expect($(".queue .qrow")?.textContent).toContain("Queued text");
    expect($(".queue .ws-att")).toBeNull();
    expect($(".queue")?.textContent).not.toContain("clip.png");
    [...document.querySelectorAll<HTMLButtonElement>(".queue button")].find(b => b.textContent === "Edit")!.click();
    await settled();
    expect(commandOf(h.script, "remove_queued")).toBeTruthy();
    h.script.receipt();
    await settled();
    expect(field("Message").value).toBe("Queued text");
    expect(dock().querySelector(".composer .ws-att")?.textContent).toContain("clip.png");
    expect(dock().querySelector('.composer [aria-label="Remove clip.png"]')).not.toBeNull();
    button("Send message now").click();
    await settled();
    expect(commandOf(h.script, "send_message")).toMatchObject({ text: "Queued text", attachments: [png] });
  });

  it("in Edit a queued message's file can be removed, and only the kept ones are sent", async () => {
    const other = { name: "other.txt", mimeType: "text/plain", data: btoa("other") };
    const queued = { id: "q1", taskId: "t", workerId: null, text: "Queued text", mode: "queue", delivery: "queued", at: 1, deliveredAt: null, failure: null, attachments: [png, other] } as Message;
    const h = mount({ status: "working", composer: true, messages: [queued] });
    expect($(".queue .ws-att")).toBeNull();
    [...document.querySelectorAll<HTMLButtonElement>(".queue button")].find(b => b.textContent === "Edit")!.click();
    await settled();
    h.script.receipt();
    await settled();
    expect([...dock().querySelectorAll(".composer .ws-att")].map(e => e.querySelector(".trunc")?.textContent)).toEqual(["clip.png", "other.txt"]);
    $<HTMLElement>('.composer [aria-label="Remove other.txt"]')!.click();
    await settled();
    button("Send message now").click();
    await settled();
    expect(commandOf(h.script, "send_message")).toMatchObject({ text: "Queued text", attachments: [png] });
  });
});
