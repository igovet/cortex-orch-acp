import type { ApprovedProjectRelease, ProjectCiRead, ProjectReleaseCheck, ProjectReleasePolicy, ProjectReleasePort, ProjectReleaseProposal } from "@cortex/workspace-domain";
import type { RealTransport } from "./real";

const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const text = (value: unknown): value is string => typeof value === "string" && value.length > 0;
const positive = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) > 0;
const sha = (value: unknown): value is string => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
const invalid = () => new Error("The machine returned incomplete release policy evidence.");
const isCheck = (v: unknown): v is ProjectReleaseCheck => record(v) && positive(v.repositoryId) && positive(v.workflowId)
  && text(v.job) && (v.artifact === null || text(v.artifact));
function policy(value: unknown): value is ProjectReleasePolicy {
  return record(value) && text(value.reference) && sha(value.sourceVersion) && Array.isArray(value.checks)
    && value.checks.length > 0 && value.checks.every(isCheck);
}
function approved(value: unknown): value is ApprovedProjectRelease {
  return record(value) && record(value.designation) && text(value.designation.policyId) && sha(value.designation.policyVersion)
    && policy(value.policy) && value.policy.sourceVersion === value.designation.policyVersion;
}
const ruleLine = (v: unknown) => record(v) && positive(v.line) && text(v.subject);
function proposal(value: unknown): ProjectReleaseProposal {
  if (!record(value) || !(value.revision === null || sha(value.revision)) || !(value.policy === null || policy(value.policy))
    || !Array.isArray(value.unmappedRules) || !value.unmappedRules.every(r => record(r) && text(r.path) && ruleLine(r))
    || !Array.isArray(value.blockers) || !value.blockers.every(text)) throw invalid();
  const d = value.discovery;
  if (d === null && value.policy === null && value.revision === null && value.blockers.length > 0) return value as ProjectReleaseProposal;
  if ((value.policy !== null) !== sha(value.revision)) throw invalid();
  if (!record(d) || typeof d.incomplete !== "boolean" || !Array.isArray(d.rules) || !Array.isArray(d.workflows)
    || !d.rules.every(r => record(r) && text(r.path) && Array.isArray(r.lines) && r.lines.every(ruleLine))
    || !d.workflows.every(w => record(w) && text(w.path) && Array.isArray(w.jobs)
      && w.jobs.every(j => record(j) && text(j.id) && Array.isArray(j.artifacts) && j.artifacts.every(a => record(a) && text(a.name))))) throw invalid();
  return value as ProjectReleaseProposal;
}

export function createProjectReleasePort(transport: Pick<RealTransport, "request">): ProjectReleasePort {
  async function observation(method: string, projectId: string, taskId: string): Promise<ProjectCiRead> {
    const raw = await transport.request(method, { projectId, taskId });
    if (!record(raw) || !(raw.blocked === null || text(raw.blocked))) throw invalid();
    const q = raw.qualification;
    if (q !== null && (!record(q) || q.profile !== "project_ci_v1" || !record(q.policy)
      || !text(q.policy.policyId) || !sha(q.policy.policyVersion) || !text(q.reference) || !["pending","qualified","blocked"].includes(String(q.state))
      || !(q.reason === null || text(q.reason)) || !(q.diagnostic == null || ["failed","incomplete","unobservable"].includes(String(q.diagnostic)))
      || !Array.isArray(q.checks) || q.checks.length === 0
      || !q.checks.every(row => {
        if (!record(row) || !isCheck(row.requirement)) return false;
        const o = row.observation, req = row.requirement;
        if (row.status === "not_run") return o === null;
        return row.status === "passed" && record(o) && o.repositoryId === req.repositoryId && o.workflowId === req.workflowId
          && positive(o.jobId) && o.job === req.job && o.reference === q.reference && positive(o.runId) && positive(o.attempt)
          && typeof o.commit === "string" && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(o.commit)
          && (req.artifact === null ? o.artifact === null : record(o.artifact) && positive(o.artifact.id) && o.artifact.name === req.artifact && sha(o.artifact.actionsArchiveSha256));
      }) || (q.state === "qualified" && (q.reason !== null || q.checks.some(row => row.status !== "passed"))))) throw invalid();
    return raw as ProjectCiRead;
  }
  return {
    async show(projectId) {
      const raw = await transport.request("projectRelease.show", { projectId });
      if (!record(raw) || typeof raw.changed !== "boolean" || !(raw.approved === null || approved(raw.approved))) throw invalid();
      return { approved: raw.approved, changed: raw.changed, proposal: raw.proposal === null ? null : proposal(raw.proposal) };
    },
    async propose(projectId) { return proposal(await transport.request("projectRelease.propose", { projectId })); },
    async approve(projectId, expectedRevision, acknowledge) {
      await transport.request("projectRelease.approve", { projectId, expectedRevision, ...(acknowledge ? { acknowledgeUnmappedRules: true } : {}) });
    },
    status: (projectId, taskId) => observation("projectRelease.status", projectId, taskId),
    observe: (projectId, taskId) => observation("projectRelease.run", projectId, taskId),
  };
}
