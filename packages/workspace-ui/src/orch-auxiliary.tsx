import { For, Show } from "solid-js";
import { effortLabel, engineLabel, modelLabel, SURFACE_LABELS, type AuxiliaryModelChoice, type AuxiliaryModelOverrides } from "@cortex/workspace-domain";
import { useWs } from "./ctx";
import { Bar, Shell, useReadOnly } from "./orch-shared";
import { Pick, SetH, Srow } from "./settings-kit";
import { useDraft } from "./settings-state";

const PURPOSES = {
  title: "Task title",
  sprint_title: "Sprint title",
  commit: "Commit message",
  squash: "Squash message",
  push: "Push summary",
  question_translation: "Worker question translation",
} satisfies Record<keyof AuxiliaryModelOverrides, string>;
const purposes = Object.keys(PURPOSES) as (keyof typeof PURPOSES)[];
const EMPTY: AuxiliaryModelOverrides = {};
const automaticId = "automatic";
const effortId = (effort: AuxiliaryModelChoice["effort"]) => effort === null ? "engine-default" : `value:${effort}`;
const effortName = (effort: AuxiliaryModelChoice["effort"]) => effort === null ? "Engine default" : effortLabel(effort);
const modelId = (route: Pick<AuxiliaryModelChoice, "engine" | "model">) => `${route.engine}/${route.model}`;

export function AuxiliaryModels() {
  const ws = useWs(), readOnly = useReadOnly();
  const m = () => ws.machine(), config = () => m().config, view = () => config().auxiliaryModels;
  const revision = () => config().revisions.auxiliary_models;
  const off = () => readOnly() ?? view()?.problem ?? (revision() === undefined ? "These settings have not been read from the machine." : undefined);
  const d = useDraft<AuxiliaryModelOverrides>({
    key: () => `${m().id}:auxiliary_models`, saved: () => config().surfaces.auxiliary_models ?? EMPTY,
    name: () => SURFACE_LABELS.auxiliary_models, where: () => m().name, revision: () => revision() ?? 0,
    commit: (value, base) => ws.run({ type: "save_surface", machineId: m().id, surface: "auxiliary_models", value, revision: base ?? revision() ?? 0 }),
    problems: () => off() ? [{ path: "auxiliary_models", message: off()! }] : [],
    stays: to => to.name === "settings" && to.machine === m().id && to.section === "orchestration" && to.page === "auxiliary",
    saveNote: () => `Saved on ${m().name}.`,
  });
  const options = () => view()?.options ?? [];
  const routes = () => [
    { id: automaticId, label: "Automatic" },
    ...options().map(route => ({ id: modelId(route), label: modelLabel(config().catalogue, route.engine, route.model), sub: engineLabel(route.engine) })),
  ];
  const automatic = () => {
    const choice = view()?.automatic;
    return choice
      ? `${engineLabel(choice.engine)} · ${modelLabel(config().catalogue, choice.engine, choice.model)} · ${effortName(choice.effort)}`
      : "No eligible light model right now";
  };

  return <Shell section="auxiliary" title="Auxiliary models" lead="Set the native engine, model and effort for each background writing job on this machine." bar={<Bar d={d} />}>
    <Show when={view()} fallback={<p role="status">Auxiliary settings have not been read from this machine.</p>}>
      <Show when={view()?.problem} fallback={
        <section class="set-grp" aria-label="Model by job">
          <SetH title="Model by job" />
          <p class="set-rec" role="status">Automatic: {automatic()}. Project routing can restrict which models run.</p>
          <div class="surface">
            <For each={purposes}>{purpose => {
              const label = PURPOSES[purpose];
              const choice = () => d.value()[purpose];
              const enabled = () => options().find(route => modelId(route) === (choice() && modelId(choice()!)));
              const available = () => enabled()?.efforts.includes(choice()!.effort);
              const pickModel = (id: string) => {
                const next = { ...d.value() };
                if (id === automaticId) delete next[purpose];
                else {
                  const route = options().find(r => modelId(r) === id);
                  if (!route?.efforts.length) return;
                  next[purpose] = { engine: route.engine, model: route.model, effort: route.efforts[0] };
                }
                d.set(next);
              };
              return <>
                <Srow t={label} d={choice() && !available() ? "Saved choice is unavailable. Choose an enabled route or Automatic." : undefined}>
                  <Pick id={`aux-${purpose}`} label={`${label} model`} width="240px" value={choice() ? enabled() ? modelId(choice()!) : "" : automaticId}
                    empty="Unavailable" options={routes()} disabled={off()} onPick={pickModel} />
                </Srow>
                <Show when={enabled()}>{route =>
                  <Srow t="Effort">
                    <Pick id={`aux-effort-${purpose}`} label={`${label} effort`} width="180px" value={available() ? effortId(choice()!.effort) : ""}
                      empty="Unavailable" options={route().efforts.map(effort => ({ id: effortId(effort), label: effortName(effort) }))} disabled={off()}
                      onPick={id => {
                        const effort = route().efforts.find(e => effortId(e) === id);
                        if (effort !== undefined) d.set({ ...d.value(), [purpose]: { ...choice()!, effort } });
                      }} />
                  </Srow>
                }</Show>
              </>;
            }}</For>
          </div>
        </section>
      }>{problem => <p role="alert">{problem()}</p>}</Show>
    </Show>
  </Shell>;
}
