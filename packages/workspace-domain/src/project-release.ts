/** The source inventory is descriptive. Only approve binds its revision to this project. */
export type ProjectReleaseDesignation = { policyId: string; policyVersion: string };
export type ProjectReleaseCheck = { repositoryId: number; workflowId: number; job: string; artifact: string | null };
export type ProjectReleasePolicy = { reference: string; sourceVersion: string; checks: ProjectReleaseCheck[] };
export type ProjectReleaseRule = { path: string; line: number; subject: string };
export type ProjectReleaseProposal = {
  revision: string | null;
  policy: ProjectReleasePolicy | null;
  unmappedRules: ProjectReleaseRule[];
  blockers: string[];
  discovery: {
    rules: { path: string; lines: { line: number; subject: string }[] }[];
    workflows: { path: string; jobs: { id: string; name?: string | null; artifacts: { name: string }[] }[] }[];
    incomplete: boolean;
  } | null;
};
export type ApprovedProjectRelease = { designation: ProjectReleaseDesignation; policy: ProjectReleasePolicy };
export type ProjectReleaseReview = { approved: ApprovedProjectRelease | null; proposal: ProjectReleaseProposal | null; changed: boolean };
export type ProjectCiObservation = {
  repositoryId: number; workflowId: number; job: string; jobId: number; reference: string; runId: number; attempt: number; commit: string;
  artifact: { id: number; name: string; actionsArchiveSha256: string } | null;
};
export type ProjectCiStatus = {
  profile: "project_ci_v1"; policy: ProjectReleaseDesignation; reference: string; state: "qualified" | "pending" | "blocked"; reason: string | null;
  diagnostic?: "failed" | "incomplete" | "unobservable" | null;
  checks: { requirement: ProjectReleaseCheck; status: "passed" | "not_run"; observation: ProjectCiObservation | null }[];
};
export type ProjectCiRead = { qualification: ProjectCiStatus | null; blocked: string | null };
export type ProjectReleasePort = {
  status(projectId: string, taskId: string): Promise<ProjectCiRead>;
  observe(projectId: string, taskId: string): Promise<ProjectCiRead>;
  show(projectId: string): Promise<ProjectReleaseReview>;
  propose(projectId: string): Promise<ProjectReleaseProposal>;
  approve(projectId: string, expectedRevision: string, acknowledgeUnmappedRules: boolean): Promise<void>;
};
