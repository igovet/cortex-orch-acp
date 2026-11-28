import { createEffect, createSignal, For, on, Show } from "solid-js";
import type { ProjectReleasePolicy, ProjectReleasePort, ProjectReleaseProposal, ProjectReleaseReview } from "@cortex/workspace-domain";
import { useWs } from "./ctx";
import { SetH } from "./settings-kit";

const why = (err: unknown) => err instanceof Error ? err.message : String(err);
const words = (code: string) => code.replaceAll("_", " ");

function PolicyChecks(props: { policy: ProjectReleasePolicy }) {
  const ws = useWs();
  return <div class="project-release__summary">
    <dl><dt>{ws.t("ciReference")}</dt><dd><code>{props.policy.reference}</code></dd>
      <dt>{ws.t("ciPolicyRevision")}</dt><dd><code>{props.policy.sourceVersion}</code></dd></dl>
    <ul><For each={props.policy.checks}>{check => <li>
      <strong>{check.job}</strong> · {ws.t("ciRepositoryId")} {check.repositoryId} · {ws.t("ciWorkflowId")} {check.workflowId}
      <Show when={check.artifact}>{artifact => <> · {ws.t("ciArtifact")} <code>{artifact()}</code></>}</Show>
    </li>}</For></ul>
  </div>;
}
export function approvalAvailable(candidate: ProjectReleaseProposal) {
  return !!candidate.revision && !!candidate.policy && !!candidate.discovery && !candidate.discovery.incomplete && !candidate.blockers.length;
}
export function ProjectReleaseSettings(props: { projectId: string; port: ProjectReleasePort; offline: boolean }) {
  const ws = useWs();
  const [review, setReview] = createSignal<ProjectReleaseReview>();
  const [candidate, setCandidate] = createSignal<ProjectReleaseProposal>();
  const [ack, setAck] = createSignal(false);
  const [busy, setBusy] = createSignal(false), [problem, setProblem] = createSignal("");
  let generation = 0;
  const load = async () => {
    const project = props.projectId, n = ++generation;
    setBusy(true); setProblem(""); setAck(false); setCandidate(undefined); setReview(undefined);
    try { const value = await props.port.show(project); if (generation === n) setReview(value); }
    catch (e) { if (generation === n) setProblem(why(e)); }
    finally { if (generation === n) setBusy(false); }
  };
  createEffect(on(() => [props.projectId, props.offline] as const, () => {
    if (!props.offline) void load();
    else { generation++; setReview(undefined); setCandidate(undefined); setAck(false); setBusy(false); setProblem(""); }
  }));
  const discover = async () => {
    if (busy() || props.offline) return;
    const project = props.projectId, n = ++generation;
    setBusy(true); setProblem(""); setAck(false); setCandidate(undefined);
    try { const value = await props.port.propose(project); if (generation === n) setCandidate(value); }
    catch (e) { if (generation === n) setProblem(why(e)); }
    finally { if (generation === n) setBusy(false); }
  };
  const alreadyApproved = (proposal: ProjectReleaseProposal) => !review()?.changed && !!proposal.policy && proposal.policy.sourceVersion === review()?.approved?.policy.sourceVersion;
  const approve = async () => {
    const target = candidate(), project = props.projectId;
    if (busy() || props.offline || !target?.revision || alreadyApproved(target) || !approvalAvailable(target) || (target.unmappedRules.length > 0 && !ack())) return;
    const n = ++generation;
    setBusy(true); setProblem("");
    try {
      await props.port.approve(project, target.revision, target.unmappedRules.length > 0 && ack());
      if (generation === n) await load();
    } catch (e) {
      if (generation === n) { setCandidate(undefined); setAck(false); setReview(undefined); setProblem(why(e)); }
    } finally { if (generation === n) setBusy(false); }
  };
  return <section class="project-release" aria-label={ws.t("ciProjectPolicy")}>
    <SetH title={ws.t("ciProjectPolicy")} />
    <div class="surface project-release__body" aria-busy={busy()}>
      <Show when={review()?.approved}>{saved => <>
        <h3>{ws.t("ciApprovedPolicy")}</h3><PolicyChecks policy={saved().policy} />
        <Show when={review()?.changed}><p role="status" class="st-warn">{ws.t("ciRulesChanged")}</p></Show>
      </>}</Show>
      <Show when={review() && !review()!.approved}><p>{ws.t("ciNoApprovedPolicy")}</p></Show>
      <button class="btn btn-line btn-sm" disabled={busy() || props.offline} onClick={discover}>{ws.t("ciDiscover")}</button>
      <Show when={candidate()}>{c => <>
        <h3>{ws.t(alreadyApproved(c()) ? "ciAlreadyApproved" : "ciProposedPolicy")}</h3>
        <Show when={c().policy}>{policy => <PolicyChecks policy={policy()} />}</Show>
        <Show when={c().discovery?.workflows.length || c().discovery?.rules.length}>
          <details><summary>{ws.t("ciInspectedFiles")}</summary><ul>
            <For each={c().discovery?.rules}>{rule => <li><code>{rule.path}</code></li>}</For>
            <For each={c().discovery?.workflows}>{flow => <li><code>{flow.path}</code><ul>
              <For each={flow.jobs}>{job => <li>{job.name ?? job.id}<For each={job.artifacts}>{artifact => <> · <code>{artifact.name}</code></>}</For></li>}</For>
            </ul></li>}</For>
          </ul></details>
        </Show>
        <Show when={c().discovery?.incomplete}><p class="st-warn">{ws.t("ciInventoryIncomplete")}</p></Show>
        <For each={c().blockers}>{item => <p class="st-warn">{words(item)}</p>}</For>
        <Show when={c().unmappedRules.length}><h4>{ws.t("ciUnmappedRules")}</h4><ul>
          <For each={c().unmappedRules}>{rule => <li><code>{rule.path}:{rule.line}</code> · {words(rule.subject)}</li>}</For>
        </ul>
          <Show when={!alreadyApproved(c()) && approvalAvailable(c())}><label><input type="checkbox" checked={ack()} onChange={e => setAck(e.currentTarget.checked)} /> {ws.t("ciAcknowledge")}</label></Show>
        </Show>
        <Show when={!alreadyApproved(c()) && approvalAvailable(c())}><button class="btn btn-primary btn-sm" disabled={busy() || props.offline || (c().unmappedRules.length > 0 && !ack())} onClick={approve}>{ws.t("ciApprove")}</button></Show>
      </>}</Show>
      <Show when={problem()}><p role="alert">{problem()}</p><button class="btn btn-line btn-sm" disabled={busy() || props.offline} onClick={load}>{ws.t("ciRefresh")}</button></Show>
    </div>
  </section>;
}

export function ProjectCiEvidence(props: { port: ProjectReleasePort; projectId: string; taskId: string; started: boolean; active: boolean }) {
  const ws = useWs();
  const [read, setRead] = createSignal<import("@cortex/workspace-domain").ProjectCiRead>();
  const [busy, setBusy] = createSignal(false), [problem, setProblem] = createSignal("");
  let generation = 0;
  const refresh = async (observe: boolean) => {
    if (!props.active || !props.started || (observe && busy())) return;
    const n = ++generation, project = props.projectId, task = props.taskId;
    setBusy(true); setRead(undefined); setProblem("");
    try {
      const receipt = await (observe ? props.port.observe(project, task) : props.port.status(project, task));
      if (generation === n) setRead(receipt);
    } catch (e) { if (generation === n) setProblem(why(e)); }
    finally { if (generation === n) setBusy(false); }
  };
  createEffect(on(() => [props.projectId, props.taskId, props.active, props.started] as const, () => {
    generation++; setRead(undefined); setBusy(false); setProblem("");
    if (props.active && props.started) void refresh(false);
  }));
  return <section class="rcard project-release" aria-label={ws.t("ciTaskEvidence")}>
    <div class="rcard-h">{ws.t("ciTaskEvidence")}</div>
    <div class="rcard-b project-release__body" aria-busy={busy()}>
      <Show when={!props.started}><p>{ws.t("ciBoundDraft")}</p></Show>
      <Show when={read()?.qualification}>{q => <>
        <h3>{ws.t(q().state === "qualified" && !read()?.blocked ? "releaseQualified" : q().state === "pending" ? "releasePending" : "releaseBlocked")}</h3>
        <dl><dt>{ws.t("ciReference")}</dt><dd><code>{q().reference}</code></dd>
          <dt>{ws.t("ciPolicyRevision")}</dt><dd><code>{q().policy.policyVersion}</code></dd></dl>
        <Show when={q().reason}>{reason => <p>{words(reason())}</p>}</Show>
        <Show when={!read()?.blocked && q().diagnostic}>{reason => <p class="st-warn">{words(reason())}</p>}</Show>
        <ul><For each={q().checks}>{check => <li>
          <strong>{check.requirement.job}</strong> · {ws.t(check.status === "passed" ? "releasePassed" : "releaseNotRun")}
          <div>{ws.t("ciRepositoryId")} {check.requirement.repositoryId} · {ws.t("ciWorkflowId")} {check.requirement.workflowId}</div>
          <Show when={check.requirement.artifact}>{name => <div>{ws.t("ciArtifact")} <code>{name()}</code></div>}</Show>
          <Show when={check.observation}>{receipt => <>
            <div>{ws.t("ciRun")} {receipt().runId} · {ws.t("ciAttempt")} {receipt().attempt} · {ws.t("ciJobId")} {receipt().jobId}</div>
            <div>{ws.t("ciCommit")} <code>{receipt().commit}</code></div>
            <Show when={receipt().artifact}>{artifact => <div>{ws.t("ciArtifactId")} {artifact().id} · {ws.t("ciActionsDigest")} <code>{artifact().actionsArchiveSha256}</code></div>}</Show>
          </>}</Show>
        </li>}</For></ul>
      </>}</Show>
      <Show when={read()?.blocked}>{reason => <p class="st-warn">{words(reason())}</p>}</Show>
      <Show when={problem()}><p role="alert">{problem()}</p></Show>
      <Show when={props.started}><button class="btn btn-line btn-sm" disabled={busy()} onClick={() => refresh(true)}>{ws.t("ciReadEvidence")}</button></Show>
    </div>
  </section>;
}
