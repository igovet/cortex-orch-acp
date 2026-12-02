import { render } from "solid-js/web";
import { emptyWorkspace, LOCAL_MACHINE_ID, type MachineFacts } from "@cortex/workspace-domain";
import { Workspace } from "../../src";
import { projection, scriptedPort, withTask } from "../support";
import "../../src/fonts.css";
import "../../src/mockup-styles.css";
import "../../src/workspace.css";
import "../../src/layout.css";
const ROUTE = "xr_0e7f4901d6f4fb14504a6392", CODEX = "codex-acp";
const base = withTask(emptyWorkspace(), "Work");
base.machines[0].connection = "connected";
const config = base.machines[0].config;
config.surfaces.user_defaults.coordinator = { engine: CODEX, model: "gpt-6-luna", effort: "high", parameters: {} };
config.setup[CODEX].status = "connected";
config.surfaces.routing.engines[CODEX].enabled = ["gpt-6-luna"];
let ready = true;
(window as unknown as {releaseCatalogue: () => void}).releaseCatalogue = () => { ready = true; };
function read(): MachineFacts[] {
 const c = structuredClone(config);
 if (ready) c.catalogue[CODEX].models = [{ id: "gpt-6-luna", routeId: ROUTE, label: "6 Luna", efforts: ["high"], observed: true }];
 return [{ machineId: LOCAL_MACHINE_ID, engineUsage: [], patch: { config: c }, catalogue: {running:false, failed:[]}, options: {
 models: ready ? [{id: ROUTE, label:"6 Luna", engine:"Codex", efforts:["high"]}] : [],
 efforts: ready ? [{id:"high",label:"High"}] : [], modes:[{id:"guarded",label:"Guarded"}], languages:[{id:"auto",label:"Auto"}] } }];
}
const s = scriptedPort();
s.port.query = (async (op: string) => op === "capabilities.get" ? {everything:true,operations:[]} : op === "project.snapshot" ? [projection("1",base)] : op === "machine.facts" ? read() : []) as typeof s.port.query;
document.documentElement.dataset.theme = "dark";
history.replaceState(null, "", `/m/${LOCAL_MACHINE_ID}/new?project=p`);
render(() => <Workspace port={s.port} />, document.getElementById("root")!);
