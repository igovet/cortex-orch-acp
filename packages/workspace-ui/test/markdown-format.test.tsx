import { render } from "solid-js/web";
import { createSignal, type JSX } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { emptySession, emptyWorkspace, LOCAL_MACHINE_ID, type Task, type WorkspaceCommand } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { ResultText } from "../src/result-text";
import { MarkdownMirror } from "../src/markdown-field";
import { blockKinds, paintMarkdown, parse } from "../src/markdown";
import { flush, projection, scriptedPort, withTask } from "./support";

// Markdown reads the same in the writing area and in the conversation, from one reading of the text, and the text itself
// is never changed: the field keeps what was typed, the sent message is that string, and a code block copies its lines.
let dispose: (() => void) | undefined;
let written: string[] = [];
let refuse = false;
beforeEach(() => {
  written = []; refuse = false;
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: vi.fn(async (text: string) => { if (refuse) throw new Error("denied"); written.push(text); }) } });
});
afterEach(() => { dispose?.(); dispose = undefined; document.body.innerHTML = ""; localStorage.clear(); Reflect.deleteProperty(navigator, "clipboard"); });
const settle = async () => { for (let i = 0; i < 8; i++) await flush(); };
const mount = (view: () => JSX.Element) => { const root = document.createElement("div"); document.body.append(root); dispose?.(); dispose = render(view, root); return root; };

/** A message with every kind of Markdown the two surfaces share. */
const RICH = [
  "# Title with **bold**",
  "## Second",
  "",
  "Plain *italic*, _also italic_, ~~gone~~, `code`, **strong** and a [link](https://example.invalid/docs).",
  "",
  "> Quoted **words**",
  "> and a second line",
  "",
  "- first item",
  "- second `item`",
  "",
  "1. one",
  "2. two",
  "",
  "---",
  "",
  "```ts",
  "const x = 1;",
  "",
  "  indented();   ",
  "```",
  "",
  "| Name | Note |",
  "| --- | :-: |",
  "| a | **b** |",
].join("\n");

/** The text of every run in the layer that carries `cls` and is not a mark, one entry per token. */
function layerTokens(root: Element, cls: string): string[] {
  const out: string[] = [];
  let current: string | null = null;
  for (const node of root.querySelectorAll(".md-l > span, .md-l")) {
    if (node.classList.contains("md-l")) { if (current !== null) out.push(current); current = null; continue; }
    const content = node.classList.contains(cls) && !node.classList.contains("md-mark");
    if (content) current = (current ?? "") + node.textContent;
    else if (current !== null) { out.push(current); current = null; }
  }
  if (current !== null) out.push(current);
  return out;
}
const texts = (root: Element, selector: string) => [...root.querySelectorAll(selector)].map(e => e.textContent);

it("reads a message into the same blocks and inline tokens in the conversation and in the writing area", () => {
  const feed = mount(() => <ResultText breaks text={RICH} />);
  const feedCopy = { h1: texts(feed, "h1"), h2: texts(feed, "h2"), strong: texts(feed, "strong"), em: texts(feed, "em"), del: texts(feed, "del"),
    code: texts(feed, ":not(pre) > code"), link: texts(feed, "a"), pre: texts(feed, "pre code"), quotes: feed.querySelectorAll("blockquote").length,
    items: feed.querySelectorAll("li").length, hr: feed.querySelectorAll("hr").length, th: texts(feed, "th") };
  const layer = mount(() => <MarkdownMirror text={RICH} field={() => undefined} />).querySelector(".mc-mirror")!;
  const lines = [...layer.querySelectorAll(".md-l")];
  const body = (n: number) => lines.filter(l => l.classList.contains("md-code-body")).slice(n).map(l => l.textContent).join("\n");
  expect(texts(layer, ".md-h1").map(t => t!.replace(/^#+\s+/, "").replace(/\*\*/g, ""))).toEqual(feedCopy.h1);
  expect(texts(layer, ".md-h2").map(t => t!.replace(/^#+\s+/, ""))).toEqual(feedCopy.h2);
  expect(layerTokens(layer, "md-strong")).toEqual(feedCopy.strong);
  expect(layerTokens(layer, "md-em")).toEqual(feedCopy.em);
  expect(layerTokens(layer, "md-del")).toEqual(feedCopy.del);
  expect(layerTokens(layer, "md-code-span")).toEqual(feedCopy.code);
  expect(layerTokens(layer, "md-link")).toEqual(feedCopy.link);
  expect([body(0)]).toEqual(feedCopy.pre);
  expect(lines.filter(l => l.classList.contains("md-box-quote") && l.classList.contains("md-first"))).toHaveLength(feedCopy.quotes);
  expect(lines.filter(l => l.classList.contains("md-li"))).toHaveLength(feedCopy.items);
  expect(lines.filter(l => l.classList.contains("md-hr"))).toHaveLength(feedCopy.hr);
  expect(feedCopy.h2).toEqual(["Second"]);
  expect(feedCopy.th).toEqual(["Name", "Note"]);
  // Both read the same blocks from the same scanner.
  expect(blockKinds(parse(RICH, true))).toEqual(["h1", "h2", "text", "quote", "text", "list", "text", "text", "list", "text", "text", "hr", "code", "table"]);
});

it("keeps every character of the source in place in the writing area's layer", () => {
  const cases = [RICH, "a  \r\nb\r\n\r\n```\r\nx\r\n```", "Unicode \u{1F600} привет é **中文**\n> שלום", "trailing  \n\n\n", "```\nunclosed fence\n# not a heading", "| a | b |\n|---|---|\n| `x|y` | esc \\| pipe | extra |"];
  for (const text of cases) {
    const lines = paintMarkdown(text);
    expect(lines.map(l => l.runs.map(r => r.text).join("")), text).toEqual(text.split(/\r\n?|\n/));
    const layer = mount(() => <MarkdownMirror text={text} field={() => undefined} />).querySelector(".mc-mirror")!;
    expect([...layer.querySelectorAll(".md-l")].map(l => l.textContent).join("\n")).toBe(text.replace(/\r\n?/g, "\n"));
    expect(layer.getAttribute("aria-hidden")).toBe("true");
  }
  // An unclosed fence is code to the end in both readings.
  expect(blockKinds(parse("```\nunclosed fence\n# not a heading", true))).toEqual(["code"]);
  expect(paintMarkdown("```\nunclosed fence\n# not a heading").map(l => l.cls)).toEqual(["md-code md-fence", "md-code md-code-body", "md-code md-code-body"]);
});

it("dims the Markdown marks in the writing area and styles what they mark", () => {
  const [head, , quote, , fence, code] = paintMarkdown("### Plan\n\n> said\n\n```sh\nls -la\n```");
  expect(head.cls).toBe("md-h md-h3");
  expect(head.runs).toEqual([{ text: "### ", cls: "md-mark" }, { text: "Plan", cls: "" }]);
  expect(quote.cls).toBe("md-quote");
  expect(quote.runs[0]).toEqual({ text: "> ", cls: "md-mark" });
  expect(fence.runs).toEqual([{ text: "```", cls: "md-mark" }, { text: "sh", cls: "md-mark md-lang" }]);
  expect(code).toEqual({ cls: "md-code md-code-body", box: fence.box, runs: [{ text: "ls -la", cls: "" }] });
  const [inline] = paintMarkdown("a **b** `c`");
  expect(inline.runs).toEqual([{ text: "a ", cls: "" }, { text: "**", cls: "md-strong md-mark" }, { text: "b", cls: "md-strong" }, { text: "**", cls: "md-strong md-mark" },
    { text: " ", cls: "" }, { text: "`", cls: "md-code-span md-mark" }, { text: "c", cls: "md-code-span" }, { text: "`", cls: "md-code-span md-mark" }]);
});

it("reads italic, strikethrough and a rule, and leaves snake_case, globs and arithmetic alone", () => {
  const root = mount(() => <ResultText text={"An *emphasised* and _also_ word, ~~struck~~ text.\n\n***\n\nsnake_case_name, src/**/*.ts and 2 * 3 * 4 stay as written.\n\nPara\n---\nAfter"} />);
  expect(texts(root, "em")).toEqual(["emphasised", "also"]);
  expect(texts(root, "del")).toEqual(["struck"]);
  expect(root.querySelectorAll("hr")).toHaveLength(2);
  expect(root.textContent).toContain("snake_case_name, src/**/*.ts and 2 * 3 * 4 stay as written.");
  expect(texts(root, "p").at(-1)).toBe("After");
});

it("gives a code block a header with its language and a Copy that copies exactly the block's lines", async () => {
  const block = "const x = 1;\n\n  indented();   \n\ttab";
  const root = mount(() => <ResultText breaks text={"Before\n\n```ts title=x\n" + block + "\n```\n\nAfter"} />);
  const panel = root.querySelector<HTMLElement>(".ws-code")!;
  expect(panel.querySelector(".ws-code-lang")?.textContent).toBe("ts");
  expect(panel.querySelector("pre")?.textContent).toBe(block);
  const copy = panel.querySelector<HTMLButtonElement>("button.ws-code-copy")!;
  expect(copy.type).toBe("button");
  expect(copy.getAttribute("aria-label")).toBe("Copy ts code");
  copy.click(); await settle();
  expect(written).toEqual([block]);
  expect(panel.querySelector(".ws-copy-note")?.textContent).toBe("Copied");
  // A refused clipboard says so and claims nothing.
  refuse = true;
  copy.click(); await settle();
  expect(written).toEqual([block]);
  expect(panel.querySelector(".ws-copy-note")?.textContent).toBe("Not copied");
  // A fence with no language has no label and an unnamed Copy; it still copies only its lines.
  refuse = false; written = [];
  const plain = mount(() => <ResultText text={"~~~\nraw <b>not html</b>\n~~~"} />);
  expect(plain.querySelector(".ws-code-lang")?.textContent).toBe("");
  expect(plain.querySelector("b")).toBeNull();
  plain.querySelector<HTMLButtonElement>(".ws-code-copy")!.click(); await settle();
  expect(written).toEqual(["raw <b>not html</b>"]);
  expect(plain.querySelector(".ws-code-copy")?.getAttribute("aria-label")).toBe("Copy code");
});

it("keeps a code block's elements and its copy state through an equal-content refresh", async () => {
  const [text, setText] = createSignal("```\nx\n```\n\nTail");
  const root = mount(() => <ResultText text={text()} />);
  const panel = root.querySelector(".ws-code");
  root.querySelector<HTMLButtonElement>(".ws-code-copy")!.click(); await settle();
  setText("```\nx\n```\n\nTail changed");
  expect(root.querySelector(".ws-code")).toBe(panel);
  expect(root.querySelector(".ws-copy-note")?.textContent).toBe("Copied");
});

function liveWorld() {
  const state = withTask(emptyWorkspace(), "Format text");
  Object.assign(state.tasks[0], { status: "working", process: "live", executionId: "e" } as Partial<Task>);
  state.sessions = [emptySession("t")];
  state.machines[0].connection = "connected";
  return state;
}
async function mountTask() {
  const p = scriptedPort({ capabilities: { everything: true, operations: [] } });
  history.replaceState(null, "", `/m/${LOCAL_MACHINE_ID}/t/t`);
  mount(() => <Workspace port={p.port} />);
  await settle(); p.emit(projection("1", liveWorld())); await settle();
  return p;
}
const field = () => document.querySelector<HTMLTextAreaElement>('.dock [aria-label="Message"]')!;
const send = () => [...document.querySelectorAll<HTMLButtonElement>(".dock button")].find(b => b.getAttribute("aria-label") === "Send message now")!;

it.each([
  ["a fenced block", "Run this:\n```sh\nnpm test -- --run\n```\n"],
  ["a quote", "> quoted line\n> second\n\nreply"],
  ["trailing spaces", "line with two trailing spaces  \nnext line   "],
  ["line breaks written as CRLF", "first\r\nsecond\r\n\r\n- item"],
  ["unicode", "привет \u{1F680} é 中文 **жирный**"],
])("sends %s exactly as the field holds it, and the layer shows that same text", async (_name, typed) => {
  const p = await mountTask();
  const el = field();
  el.value = typed;
  const seen = el.value;
  el.dispatchEvent(new Event("input", { bubbles: true })); await settle();
  // The field is the source: nothing rewrote it, and what the browser keeps of a CRLF is what is sent.
  expect(el.value).toBe(seen);
  expect(seen.replace(/\r\n?/g, "\n")).toBe(typed.replace(/\r\n?/g, "\n"));
  const layer = el.parentElement!.querySelector(".mc-mirror")!;
  expect(el.parentElement!.classList.contains("mc-field")).toBe(true);
  expect(layer.getAttribute("aria-hidden")).toBe("true");
  expect([...layer.querySelectorAll(".md-l")].map(l => l.textContent).join("\n")).toBe(seen.replace(/\r\n?/g, "\n"));
  send().click(); await settle();
  const sent = p.commands.map(c => c.payload as WorkspaceCommand).filter(c => c.type === "send_message") as Extract<WorkspaceCommand, { type: "send_message" }>[];
  expect(sent.map(c => c.text)).toEqual([seen]);
  expect(field().value).toBe("");
});

it("keeps composition state separate and leaves the composed text untouched", async () => {
  await mountTask();
  const el = field(), box = el.parentElement!;
  el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
  await settle();
  expect(box.hasAttribute("data-composing")).toBe(true);
  el.value = "**中"; el.dispatchEvent(new Event("input", { bubbles: true })); await settle();
  expect(box.querySelector(".mc-mirror")?.textContent).toBe("**中");
  el.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true }));
  await settle();
  expect(box.hasAttribute("data-composing")).toBe(false);
  expect(el.value).toBe("**中");
});

function nativeInput(el: HTMLTextAreaElement, inputType: string, data?: string, cancelable = false) {
  const event = new InputEvent(cancelable ? "beforeinput" : "input", { bubbles: true, inputType, data, cancelable });
  el.dispatchEvent(event);
  return event;
}
function key(el: HTMLElement, name: string, options: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...options });
  el.dispatchEvent(event);
  return event;
}

it("preserves the native caret and selection when a local input updates the draft, including native undo/redo events", async () => {
  await mountTask();
  const el = field();
  const value = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!;
  const writes = vi.fn((next: string) => value.set!.call(el, next));
  Object.defineProperty(el, "value", { get: () => value.get!.call(el), set: writes });
  el.focus();
  for (const [text, type] of [["one **longer** word", "insertText"], ["one **long** word", "historyUndo"], ["one **longer** word", "historyRedo"]]) {
    value.set!.call(el, text);
    el.setSelectionRange(8, 9);
    nativeInput(el, type);
    await settle();
    expect([el.selectionStart, el.selectionEnd]).toEqual([8, 9]);
  }
  expect(document.activeElement).toBe(el);
  expect(writes).not.toHaveBeenCalled();
  for (const name of ["z", "a", "c", "v", "x"]) expect(key(el, name, { ctrlKey: true }).defaultPrevented).toBe(false);
  expect(key(el, "Z", { ctrlKey: true, shiftKey: true }).defaultPrevented).toBe(false);
});

it("dispatches native undo and redo for the focused text input, not for other controls or composition", async () => {
  await mountTask();
  const input = document.createElement("input");
  document.body.append(input);
  const exec = vi.fn(() => true);
  const old = Object.getOwnPropertyDescriptor(document, "execCommand");
  Object.defineProperty(document, "execCommand", { configurable: true, value: exec });
  try {
    input.focus();
    expect(key(input, "z", { ctrlKey: true }).defaultPrevented).toBe(true);
    expect(key(input, "Z", { ctrlKey: true, shiftKey: true }).defaultPrevented).toBe(true);
    expect(key(input, "y", { ctrlKey: true }).defaultPrevented).toBe(true);
    expect(key(input, "я", { ctrlKey: true, code: "KeyZ" }).defaultPrevented).toBe(true);
    expect(key(input, "Я", { ctrlKey: true, shiftKey: true, code: "KeyZ" }).defaultPrevented).toBe(true);
    expect(key(input, "н", { metaKey: true, code: "KeyY" }).defaultPrevented).toBe(true);
    for (const [letter, code] of [["ф", "KeyA"], ["с", "KeyC"], ["ч", "KeyX"], ["м", "KeyV"]])
      expect(key(input, letter, { ctrlKey: true, code }).defaultPrevented).toBe(false);
    expect(key(input, "z", { ctrlKey: true, isComposing: true }).defaultPrevented).toBe(false);
    expect(key(field(), "z", { ctrlKey: true }).defaultPrevented).toBe(false);
    exec.mockReturnValueOnce(false);
    expect(key(input, "z", { ctrlKey: true }).defaultPrevented).toBe(false);
    const wrapper = document.createElement("div");
    document.body.append(wrapper);
    wrapper.append(input);
    input.focus();
    wrapper.className = "terminal";
    expect(key(input, "z", { ctrlKey: true }).defaultPrevented).toBe(false);
    wrapper.className = "mc-field";
    wrapper.setAttribute("data-composing", "");
    expect(key(input, "z", { ctrlKey: true }).defaultPrevented).toBe(false);
    wrapper.removeAttribute("data-composing");
    input.readOnly = true;
    expect(key(input, "z", { ctrlKey: true }).defaultPrevented).toBe(false);
    input.readOnly = false;
    input.type = "checkbox";
    expect(key(input, "z", { ctrlKey: true }).defaultPrevented).toBe(false);
    expect(exec.mock.calls).toEqual([["undo"], ["redo"], ["redo"], ["undo"], ["redo"], ["redo"], ["undo"]]);
  } finally {
    input.remove();
    if (old) Object.defineProperty(document, "execCommand", old); else Reflect.deleteProperty(document, "execCommand");
  }
});

it("pairs the third backtick as one edit and leaves Enter available inside and after the closing fence", async () => {
  const p = await mountTask();
  const el = field();
  el.value = "Example:\n``";
  nativeInput(el, "insertText");
  expect(key(el, "`").defaultPrevented).toBe(true);
  expect(el.value).toBe("Example:\n```\n\n```");
  expect(el.selectionStart).toBe("Example:\n```\n".length);
  expect(el.selectionEnd).toBe(el.selectionStart);
  expect(key(el, "Enter").defaultPrevented).toBe(false);
  el.setSelectionRange(el.value.length, el.value.length);
  expect(key(el, "Enter").defaultPrevented).toBe(false);
  expect(p.commands.some(c => (c.payload as WorkspaceCommand).type === "send_message")).toBe(false);
  el.value += "\nDone";
  nativeInput(el, "insertText");
  expect(key(el, "Enter").defaultPrevented).toBe(true);
  await settle();
  expect(p.commands.some(c => (c.payload as WorkspaceCommand).type === "send_message")).toBe(true);
});

it("does not cancel the editor's own beforeinput when the generated fence starts with a backtick", async () => {
  await mountTask();
  const el = field();
  el.focus();
  el.value = "``";
  const old = Object.getOwnPropertyDescriptor(document, "execCommand");
  const insert = vi.fn((command: string, _ui: boolean, text: string) => {
    expect(command).toBe("insertText");
    expect(nativeInput(el, "insertText", "`", true).defaultPrevented).toBe(false);
    el.setRangeText(text, el.selectionStart, el.selectionEnd, "end");
    nativeInput(el, "insertText", text);
    return true;
  });
  Object.defineProperty(document, "execCommand", { configurable: true, value: insert });
  try {
    expect(key(el, "`").defaultPrevented).toBe(true);
    expect(el.value).toBe("```\n\n```");
    expect(insert).toHaveBeenCalledOnce();
  } finally {
    if (old) Object.defineProperty(document, "execCommand", old); else Reflect.deleteProperty(document, "execCommand");
  }
});

it("pairs a backtick delivered without keydown, after the native beforeinput transaction ends", async () => {
  await mountTask();
  const el = field();
  el.value = "``";
  nativeInput(el, "insertText");
  expect(nativeInput(el, "insertText", "`", true).defaultPrevented).toBe(true);
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(el.value).toBe("```\n\n```");
  expect(el.selectionStart).toBe(4);
});

it("leaves inline backticks, an existing fence closer, and pasted or composed text alone", async () => {
  await mountTask();
  const el = field();
  for (const text of ["Inline ``", "```txt\na\n``"]) {
    el.value = text;
    expect(nativeInput(el, "insertText", "`", true).defaultPrevented).toBe(false);
    expect(el.value).toBe(text);
  }
  el.value = "``";
  expect(nativeInput(el, "insertFromPaste", "`", true).defaultPrevented).toBe(false);
  el.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
  expect(nativeInput(el, "insertText", "`", true).defaultPrevented).toBe(false);
  expect(el.value).toBe("``");
});
