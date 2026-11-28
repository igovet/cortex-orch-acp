import { createEffect, createMemo, createSignal, For, on, onCleanup, Show, type Accessor } from "solid-js";
import type { ResultBinding, ResultQaPort, SideChatEntry } from "@cortex/workspace-domain";
import { useWs } from "./ctx";
import { reworkBinding, type SessionModel } from "./session-model";
import { acceptBlocked } from "./review-model";
import { ResultText } from "./result-text";
import { sideChatReason } from "./side-chat";

type Attempt = { pending: boolean; question: string; requestId: string };
type Target = ResultBinding & { version: number };
export const resultKey = (binding: ResultBinding) => JSON.stringify([binding.taskId, binding.sourceVersion, binding.digest]);
const sessions = new WeakMap<ResultQaPort, Map<string, Attempt>>();
const changes = new WeakMap<ResultQaPort, ReturnType<typeof createSignal<number>>>();

export function createResultQuestions(port: ResultQaPort | undefined, target: Accessor<Target | null>, active: Accessor<boolean>, onLocalAsk: () => void) {
  const [entries, setEntries] = createSignal<SideChatEntry[]>([]);
  const [error, setError] = createSignal("");
  const [pending, setPending] = createSignal(false);
  const [retry, setRetry] = createSignal(0);
  const key = createMemo(() => { const t = target(); return t ? resultKey(t) : null; });
  const attempts = port && (sessions.get(port) ?? new Map<string, Attempt>());
  const updated = port && (changes.get(port) ?? createSignal(0));
  if (port && attempts && updated) { sessions.set(port, attempts); changes.set(port, updated); }
  createEffect(on(key, () => { setEntries([]); setError(""); }));
  createEffect(on([key, active, retry, () => updated?.[0]()], () => {
    const binding = target(), scope = key();
    setPending(!!scope && !!attempts?.get(scope)?.pending);
    if (!port || !binding || !active()) return;
    let alive = true, timer: ReturnType<typeof setTimeout>;
    onCleanup(() => { alive = false; clearTimeout(timer); });
    const { taskId, sourceVersion, digest } = binding;
    const exact = { taskId, sourceVersion, digest };
    const failed = (e: unknown) => { if (alive) setError(e instanceof Error ? e.message : "Could not read result questions."); };
    const follow = (list: SideChatEntry[]) => {
      if (!alive) return;
      setEntries([...list]);
      const running = list.filter(entry => entry.state === "running");
      if (!running.length) return;
      timer = setTimeout(async () => {
        try {
          const replies = await Promise.all(running.map(async entry => {
            const next = await port.poll(exact, entry.id);
            if (!next || next.id !== entry.id) throw new Error("Could not check the answer. Refresh to try again.");
            return next;
          }));
          const byId = new Map(replies.map(entry => [entry.id, entry]));
          follow(list.map(entry => byId.get(entry.id) ?? entry));
        } catch (e) { failed(e); }
      }, 1500);
    };
    const read = async () => {
      try { follow(await port.history(exact)); } catch (e) { failed(e); }
    };
    void read();
  }));
  return { entries, error, pending, key, target, retry() { setError(""); setRetry(n => n + 1); },
    async ask(question: string, draftVersion?: string) {
      const t = target(), scope = key();
      if (!port || !attempts || !updated || !t || !scope || !question.trim()) return false;
      const previous = attempts.get(scope);
      if (previous?.pending) return false;
      const requestId = draftVersion ?? (previous?.question === question ? previous.requestId : crypto.randomUUID());
      const attempt = { pending: true, question, requestId };
      attempts.set(scope, attempt); setPending(true); setError("");
      if (active()) onLocalAsk();
      try {
        const { taskId, sourceVersion, digest } = t;
        const reply = await port.ask({ taskId, sourceVersion, digest, question, requestId });
        if (!reply.ok) throw new Error(reply.message);
        attempts.delete(scope);
        if (key() === scope) setEntries(list => [...list.filter(e => e.id !== reply.entry.id), reply.entry]);
        return true;
      } catch (e) { if (key() === scope) setError(e instanceof Error ? e.message : "Could not send the question."); return false; }
      finally { attempt.pending = false; updated[1](n => n + 1); if (key() === scope) setPending(false); }
    },
  };
}
export type ResultQuestions = ReturnType<typeof createResultQuestions>;

/** An imperative only offers the owner a button. It never changes what Enter sends. */
export function suggestsEdit(question: string) {
  if (question.includes("?")) return false;
  const words = question.trim().toLowerCase().split(/[\s,.!:]+/u);
  const verb = ["please", "пожалуйста"].includes(words[0]) ? words[1] : words[0];
  return ["fix", "change", "update", "rename", "remove", "replace", "add", "implement",
    "исправь", "исправьте", "измени", "измените", "добавь", "добавьте",
    "удали", "удалите", "переименуй", "переименуйте", "замени", "замените"].includes(verb);
}
export function ResultQuestionHistory(props: { discussion: ResultQuestions; model: Accessor<SessionModel> }) {
  const ws = useWs();
  const [sending, setSending] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const available = () => !acceptBlocked(props.model().view.task) && reworkBinding(props.model().view, true);
  function reopen(question: string) {
    const target = q.target(), bound = available();
    if (!target || !bound || sending() || ws.gate("rework_task")) return;
    const send = async () => {
      const now = q.target(), current = available();
      if (!now || !current || resultKey(now) !== resultKey(target) || current.expectedVersion !== bound.expectedVersion || sending()) return false;
      setSending(true); setProblem("");
      try {
        const receipt = await ws.run({ type: "rework_task", taskId: target.taskId, ...bound, resultVersion: target.sourceVersion, resultDigest: target.digest, text: question });
        if (!receipt.ok && q.key() === resultKey(target)) setProblem(receipt.message);
        return receipt.ok;
      } finally { setSending(false); }
    };
    if (props.model().view.task.reworkWarnings?.includes("dependents_started")) ws.open({ kind: "confirm", title: "Return this task for rework?", note: "Dependent sprint tasks already started using the old result.", action: "Send and reopen", go: send });
    else void send();
  }
  const q = props.discussion;
  return <Show when={q.entries().length}><section class="result-questions" aria-label={`${ws.t("resultQuestionsTitle")} v${q.target()?.version}`}>
    <h3>{ws.t("resultQuestionsTitle")} v{q.target()?.version}</h3>
    <For each={q.entries()}>{entry => <article>
      <p class="ws-result-question">{entry.question}</p>
      <Show when={entry.state === "done"}><ResultText breaks text={entry.answer ?? ""} /></Show>
      <Show when={entry.state === "running"}><span role="status">Answering…</span></Show>
      <Show when={entry.state === "failed" || entry.state === "interrupted"}><p>{sideChatReason(entry)}</p></Show>
      <Show when={available() && suggestsEdit(entry.question)}><button type="button" class="btn btn-line btn-sm" {...ws.needs("rework_task")} disabled={sending()} onClick={() => reopen(entry.question)}>{ws.t("resultReopenWith")}</button></Show>
    </article>}</For>
    <Show when={problem()}><p role="alert">{problem()}</p></Show>
  </section></Show>;
}
