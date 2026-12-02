import { ProjectReleaseSettings } from "./project-release";
import { Show } from "solid-js";
import { capabilityOf, FEATURES, machineDefaults } from "@cortex/workspace-domain";
import { useWs } from "./ctx";
import { FieldEdit } from "./field-edit";
import { A, I, OverviewShown, useWantOverview } from "./kit";
import { Whole } from "./layout";
import type { ProjectSummary } from "./selectors";
import { SetH, Srow } from "./settings-kit";

/** These commands become ordinary tasks: review, verification and Ready to merge apply to them like any other work. */
export function KnowledgePage(props: { summary: ProjectSummary }) {
  const ws = useWs();
  const off = () => props.summary.offline ? `${props.summary.machine.name} is offline` : undefined;
  const create = async (description: string, run: typeof ws.run, draftTitle: string) => {
    const { settings } = machineDefaults(props.summary.machine);
    const receipt = await run({ type: "create_task", projectId: props.summary.project.id, description, ...(draftTitle ? { draftTitle } : {}), settings, checkout: { kind: "main" } });
    if (!receipt.ok || !receipt.entityId) return false;
    if (!draftTitle && ws.can(capabilityOf("generate_title"))) void ws.run({ type: "generate_title", taskId: receipt.entityId });
    ws.go({ name: "task", machine: props.summary.machine.id, task: receipt.entityId });
    return true;
  };
  // The scope or the skill is written in the shared composer; the plane creates an ordinary draft task, which does not start.
  const ask = (title: string, label: string, prefix: string, placeholder: string, optional: boolean) => ws.open({ kind: "describe", title, label, placeholder, optional, send: "Create the task",
    effect: "Creates a task in this project. It does not start until you start it.", settings: machineDefaults(props.summary.machine).settings, go: async (scope, run, draftTitle) => {
      const description = ws.store.mode === "real" ? String((await ws.store.machineAction("workflow.describe", {action:prefix, scope})).description) : `${prefix}: ${scope}`;
      return create(description, run, draftTitle);
    } });
  const button = (text: string, run: () => void) => <button class="btn btn-line btn-sm" aria-disabled={off() ? "true" : undefined} data-why={off()} onClick={() => { if (!off()) run(); }}>{text}</button>;
  return <div class="page"><div class="page-in">
    <div class="page-h"><div><h1>Knowledge and skills</h1><p>Each of these creates an ordinary task, with the usual review and Ready to merge. You start it.</p></div></div>
    <div class="surface">
      <Srow t="Harvest project knowledge" d="Reads the project and writes what future tasks should know into its docs.">{button("Collect knowledge…", () => ask("Collect project knowledge", "Scope, optional", "harvest", "Scope, optional. Leave it empty to cover the whole project…", true))}</Srow>
      <Srow t="Refresh knowledge" d="Updates the existing docs from the current source.">{button("Refresh knowledge…", () => ask("Refresh project knowledge", "Scope, optional", "harvest-refresh", "Scope, optional. Leave it empty to cover the whole project…", true))}</Srow>
      <Srow t="Project skills" d="Create a skill, change one, or import one from a link.">{button("New skill…", () => ask("New project skill", "What should the skill do", "skill-management", "Describe the skill, or paste a link to import…", true))}</Srow>
    </div>
  </div></div>;
}

export function ProjectSettingsPage(props: { summary: ProjectSummary }) {
  const ws = useWs();
  const p = () => props.summary.project, m = () => props.summary.machine;
  const own = () => { const c = m().config.projects[p().id]; return [c?.routing ? "its own routing file" : null, c?.ceiling ? "its own limits" : null].filter(Boolean).join(" and "); };
  useWantOverview();
  return <div class="page"><div class="page-in">
    <div class="page-h"><div><h1>Project settings</h1><p>What sets this project apart from its machine.</p></div></div>
    <div class="surface">
      <Srow t="Name" d="A new project starts with its folder's name."><FieldEdit class="ws-name-edit" label="Project name" value={p().name} off={ws.gate("rename_project")} save={name => ws.run({ type: "rename_project", projectId: p().id, name })} /></Srow>
      <Srow t="Repository" d="Folder on this machine."><span class="mono">{p().repository}</span></Srow>
      <Srow t="Open branch" d="Currently checked out."><span style={{ "max-width": "24ch", "min-width": "0" }}><Whole class="mono" text={p().openBranch} /></span></Srow>
      <Srow t="Git default branch" d="Tasks merge here unless you pick another target."><span class="mono">{p().defaultBranch}</span></Srow>
      <Srow t="Machine" d="Where this project lives."><OverviewShown inline><A class="lnk" to={{ name: "settings", section: "overview", machine: m().id }}>{m().name}</A></OverviewShown></Srow>
      <Srow t="Worktrees" d="New worktrees for this project go under the machine's folder."><OverviewShown inline><A class="lnk mono" to={{ name: "settings", section: "worktrees", machine: m().id }}>{m().worktreeRoot}</A></OverviewShown></Srow>
    </div>
    <Show when={ws.can(FEATURES.projectRelease) && ws.store.projectRelease}>{port => <ProjectReleaseSettings port={port()} projectId={p().id} offline={props.summary.offline} />}</Show>
    <SetH title="Orchestration" />
    <div class="surface"><Srow t="Project override" d={own() ? `This project has ${own()}.` : "Follows the machine."}>
      <button class="btn btn-line btn-sm" onClick={() => { ws.settings.setScope(p().id); ws.go({ name: "settings", section: "orchestration", machine: m().id, page: "routing" }); }}><I n="sliders" s={12} />Open overrides</button>
    </Srow></div>
    <Show when={props.summary.offline}><div class="cap faint">{m().name} is offline. This is what it last reported.</div></Show>
  </div></div>;
}
