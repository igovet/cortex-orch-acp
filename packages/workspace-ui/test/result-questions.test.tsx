import { render } from "solid-js/web";
import { afterEach, expect, it, vi } from "vitest";
import { emptySession, emptyWorkspace, type ResultQaPort, type SideChatEntry } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import { suggestsEdit } from "../src/result-questions";
import { createResultQaPort } from "../src/port/side-chat";
import { flush, projection, scriptedPort, withTask } from "./support";

let dispose: (() => void) | undefined;
afterEach(() => { dispose?.(); document.body.innerHTML = ""; localStorage.clear(); });
const entry = (question: string): SideChatEntry => ({ id: "one", question, at: 1, state: "done", answer: "The check passed." });
const settle = async () => { for (let i = 0; i < 6; i++) await flush(); };
async function mount(port?: ResultQaPort) {
  const p = scriptedPort({ capabilities: { everything: true, operations: [] } });
  p.port.resultQa = port;
  const state = withTask(emptyWorkspace(), "Review");
  const t = state.tasks[0]; Object.assign(t, { status: "review", workspaceDigest: "digest", reworkAvailable: false, resultReworkAvailable: true,
    reworkVersion: "19", reworkOwnerEpoch: "2", reworkExecutionId: "e",
    result: { kind: "answer", acceptanceAvailable: true, sourceVersion: "17", version: 1, digest: "digest", summary: "Answer", checks: [] } });
  state.machines[0].connection = "connected";state.sessions=[emptySession(t.id)];
  history.replaceState(null, "", "/m/local/t/t");
  const root = document.createElement("div"); document.body.append(root);
  dispose = render(() => <Workspace port={p.port} draftNamespace={["results-test"]} />, root);
  await settle(); p.emit(projection("1", state)); await settle();
  return { p, state };
}
const field = () => [...document.querySelectorAll<HTMLTextAreaElement>('.dock textarea')].find(el => !el.closest("[hidden],[data-parked]"))!;
const write = (value: string) => { field().value = value; field().dispatchEvent(new Event("input", { bubbles:true })); };
const enter = () => field().dispatchEvent(new KeyboardEvent("keydown", { key:"Enter", bubbles:true, cancelable:true }));
const button = (name: string) => [...document.querySelectorAll<HTMLButtonElement>("button")].find(b=> !b.closest("[hidden],[data-parked]") && (b.textContent?.trim()===name || b.getAttribute("aria-label")===name));
const enableQuestions = async () => { button("Ask about result…")!.click(); await settle(); };
it("routes Enter to the exact saved result and restores both sides of the exchange on remount", async () => {
  const rows: SideChatEntry[] = [];
  const ask = vi.fn<ResultQaPort["ask"]>(async ({question}) => { const e=entry(question);rows.push(e);return {ok:true,entry:e}; });
  const port = { ask,history:async()=>rows,poll:async()=>null };
  const {p}=await mount(port);await enableQuestions();write("What changed?");enter();enter();await settle();
  expect(ask).toHaveBeenCalledTimes(1);
  expect(ask.mock.calls[0][0]).toMatchObject({taskId:"t",sourceVersion:"17",digest:"digest",question:"What changed?"});
  expect(p.commands).toHaveLength(0);expect(field().value).toBe("");
  expect(document.querySelector(".result-questions")?.textContent).toContain("The check passed.");
  expect(button("Request these changes and reopen")).toBeUndefined();
  dispose?.();document.body.innerHTML="";await mount(port);
  expect(document.querySelector(".result-questions")?.textContent).toContain("What changed?");
});
it("offers a bound one-click rework only when the owner clicks the suggestion",async()=>{
 const rows=[entry("Исправь текст кнопки")];const {p}=await mount({history:async()=>rows,ask:vi.fn(),poll:async()=>null});
 expect(p.commands).toHaveLength(0);expect(button("Return for rework")).toBeUndefined();button("Request these changes and reopen")!.click();await settle();
 expect(p.commands.map(x=>x.payload)).toEqual([{type:"rework_task",taskId:"t",expectedVersion:"19",executionId:"e",ownerEpoch:"2",resultVersion:"17",resultDigest:"digest",text:rows[0].question}]);
});
it("preserves a new version's draft when an old acknowledgement arrives",async()=>{
 let release!:(r:{ok:true;entry:SideChatEntry})=>void;
 const {p,state}=await mount({history:async()=>[],ask:()=>new Promise(r=>{release=r}),poll:async()=>null}); await enableQuestions();
 write("Question one");enter();await settle();
 const next={...state.tasks[0],workspaceDigest:"new",result:{...state.tasks[0].result!,version:2,sourceVersion:"21",digest:"new"}};
 p.emit(projection("2",{...state,tasks:[next]}));await settle();expect(field().value).toBe("");
 write("Draft two");release({ok:true,entry:entry("Question one")});await settle();expect(field().value).toBe("Draft two");expect(p.commands).toHaveLength(0);
});
it("an in-flight question belongs to its original task through navigation and a repeated Enter", async () => {
  let finish!: () => void;
  const saved: SideChatEntry[] = [];
  const ask = vi.fn<ResultQaPort["ask"]>(({ question }) => new Promise(resolve => {
    finish = () => { const answer = entry(question); saved.push(answer); resolve({ ok: true, entry: answer }); };
  }));
  const { p, state } = await mount({ ask, history: async binding => binding.taskId === "t" ? saved : [], poll: async () => null });
  const other = { ...state.tasks[0], id: "other", title: "Other task" };
  p.emit(projection("2", { ...state, tasks: [...state.tasks, other], sessions: [...state.sessions, emptySession("other")] }));
  await settle();
  const go = async (id: string) => {
    history.pushState(null, "", "/m/local/t/" + id);
    window.dispatchEvent(new PopStateEvent("popstate"));
    await settle();
  };
  await enableQuestions(); write("Original task question"); enter(); await settle();
  expect(ask).toHaveBeenCalledTimes(1); await go("other");
  expect(field().value).toBe("");
  write("Keep the other draft"); await go("t"); await enableQuestions(); enter(); await settle();
  expect(ask).toHaveBeenCalledTimes(1);
  await go("other"); finish(); await settle();
  expect(field().value).toBe("Keep the other draft");
  expect(p.commands).toHaveLength(0);
  await go("t"); expect(field().value).toBe("");
});
it("keeps an unanswered draft and retries with the identical request identity",async()=>{
 const ask=vi.fn<ResultQaPort["ask"]>(async()=>({ok:false,code:"offline",message:"No confirmation"}));
 const {p}=await mount({ask,history:async()=>[],poll:async()=>null});await enableQuestions();write("Why?");enter();await settle();expect(field().value).toBe("Why?");
 enter();await settle();expect(ask).toHaveBeenCalledTimes(2);expect(ask.mock.calls[0]).toEqual(ask.mock.calls[1]);expect(p.commands).toHaveLength(0);
});
it("a machine without Q&A cannot silently request changes",async()=>{
 const {p}=await mount();await enableQuestions();write("Change the button");enter();await settle();expect(p.commands).toHaveLength(0);expect(field().value).toBe("Change the button");
 button("Request changes…")!.click();await settle();expect(document.querySelector<HTMLTextAreaElement>('dialog[open] textarea')!.value).toBe("Change the button");
});
it("never interprets a possible edit as permission to act",()=>{
 expect(suggestsEdit("Can you fix it?")).toBe(false);expect(suggestsEdit("Почему упал тест?")).toBe(false);
 expect(suggestsEdit("Please fix the label")).toBe(true);
});
it("uses the exact machine actions and preserves binding for a late poll",async()=>{
 const e=entry("Why?");const call=vi.fn(async (_p:string,request:Record<string,unknown>)=>({ok:true,result: request.action==="result_qa_history"?{entries:[e]}:{entry:e}}));
 const p=createResultQaPort(call,()=>"p"),binding={taskId:"t",sourceVersion:"17",digest:"digest"};
 await p.ask({...binding,requestId:"q1",question:"Why?"});await p.poll(binding,e.id);await p.history(binding);
 expect(call.mock.calls.map(([,params])=>params)).toEqual([{action:"result_question",...binding,requestId:"q1",question:"Why?"},{action:"result_qa_poll",...binding,entryId:e.id},{action:"result_qa_history",...binding}]);
});
