import { createEffect, createMemo, on, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import { workspaceCopy } from "./copy";
import { useWs } from "./ctx";
import { I, Keyed } from "./kit";
import { ActionBar } from "./layout";
import { orchTo, useReadOnly } from "./orch-shared";
import { registryToken, queryProblem, REMOTE_REFUSED, type Answer, type CatalogArgument, type CatalogCard, type CatalogId, type CatalogPlan, type CatalogSummary, type InstallRequest, type InstallResult, type Isolation, type MarketplacePort, type ProbeDraft, type ProbeResult, type Refused, type ToolHint } from "./port/marketplace";
import { Chk, Seg, SetH, Srow } from "./settings-kit";

/** Why a whole catalog card cannot be installed. */
export const CARD_REASONS: Record<string, string> = {
  remote_only: "It is offered only as a remote (HTTP) server. Only local servers can be installed from here.",
  no_packages: "Its record lists no package to install.",
  no_supported_package: "None of its packages can be installed here.",
};
/** Why one package of a card cannot be installed. */
export const ROW_REASONS: Record<string, string> = {
  invalid_package: "The package record is malformed.",
  stdio_required: "It is not a local process (stdio) server.",
  invalid_package_pin: "Its version is not pinned to one exact release.",
  unsupported_registry: "It comes from a registry other than npm, PyPI or Docker (OCI).",
  unsupported_registry_base: "It uses a registry address other than the default one.",
  unsupported_package_metadata: "It uses runtime hints, or more arguments or variables than supported.",
  unsupported_environment: "Its environment variables are unsupported, repeated or too many.",
  unsupported_runtime_argument: "It needs a runtime argument that is not supported.",
  unsupported_package_argument: "It needs a secret or complex command-line argument.",
};
/** A value of a map keyed by names the catalog chose: only an own entry counts, never `constructor` or `__proto__` of the prototype. */
const own = <T,>(map: Record<string, T>, name: string): T | undefined => Object.prototype.hasOwnProperty.call(map, name) ? map[name] : undefined;
const reasonWords = (code: string, table: Record<string, string>) => table[code] ?? `It cannot be installed here (${code}).`;

/** Words for a refusal of search, card, probe or install. Service messages are sanitized and never carry a value. */
const WORDS: Record<string, string> = {
  offline: "The machine service is unavailable.",
  no_answer: "The machine did not answer. Nothing was saved.",
  invalid_response: "The machine answered in a form this app cannot read.",
  remote_operation_refused: REMOTE_REFUSED,
  machine_busy: "The machine is busy with other checks. Try again in a moment.",
  machine_tool_timeout: "The machine did not finish in time. Nothing was installed.",
  mcp_marketplace_curl_missing: "This computer has no /usr/bin/curl, which the catalog needs.",
  mcp_marketplace_timeout: "The catalog did not answer in time. Try again.",
  mcp_marketplace_rate_limited: "The catalog is limiting requests. Wait a moment, then try again.",
  mcp_marketplace_unavailable: "The catalog is unavailable right now.",
  mcp_marketplace_not_found: "The catalog no longer has this server version.",
  mcp_marketplace_response_limit: "The catalog answered with more than this app reads.",
  mcp_marketplace_invalid_response: "The catalog answered with something this app cannot read.",
  mcp_marketplace_plan_changed: "The catalog entry changed since you opened it. Read it again to see the current plan.",
  mcp_marketplace_none_consent_required: "Confirm running without the sandbox first.",
  mcp_marketplace_unsupported_containment: "This package cannot run with the chosen isolation. Choose the other one.",
  mcp_marketplace_cache_unavailable: "The private download cache for this package could not be prepared.",
  mcp_marketplace_probe_empty: "The server started but listed no tools, so there is nothing to grant. It was not installed.",
  mcp_marketplace_probe_failed: "The server did not start, or its tool list was malformed. Nothing was installed. Check the values you entered.",
  mcp_marketplace_probe_timeout: "The server did not list its tools within the time limit. Nothing was installed. A first start can download a lot: try again, or check the network.",
  mcp_marketplace_probe_cleanup_unconfirmed: "The probe could not confirm that the server stopped, so nothing can be installed from it. Check for a leftover process or container before you try again.",
  mcp_marketplace_probe_required: "The probe expired or no longer matches these inputs. Probe again.",
  mcp_marketplace_grants_unconfirmed: "Confirm the allowed tools and the read-only tools first.",
  mcp_marketplace_grants_invalid: "The chosen tools do not match what the probe listed. Probe again.",
  mcp_marketplace_name_taken: "A server with this name is already in the list. Choose another name, then probe again.",
  mcp_marketplace_install_failed: "The install did not complete. Nothing was added.",
  invalid_expected_revision: "The server list could not be matched. Wait for it to be read again, then confirm again.",
  registry_revision_unknown: "The server list has not been read yet. Wait for it, then confirm again.",
  revision_conflict: "The MCP server list changed since you looked, and nothing was written. It was read again: review it, then tick both confirmations again to install.",
  not_installed: "The machine did not confirm the install, and the server is not in the list. Tick both confirmations again to try once more.",
  entry_unconfirmed: "A server with this name is in the list, but this install was not confirmed. Review it under Servers before doing anything else.",
  outcome_unknown: "The machine did not confirm the install, and the list could not be read. Check the list before trying again.",
  saved_list_unread: "The install was saved, but the server list could not be read again. Check the list before doing anything else.",
  conflict_list_unread: "The MCP server list changed since you looked, and nothing was written. It could not be read again. Check the list before trying again.",
};
const words = (r: Refused) => WORDS[r.code] ?? r.message;
/** Refusals whose sanitized message adds a fact the words above cannot know, such as a leftover container's name. */
const DETAIL = new Set(["mcp_marketplace_probe_cleanup_unconfirmed", "mcp_marketplace_probe_failed", "mcp_marketplace_unsupported_containment", "mcp_marketplace_cache_unavailable"]);
/** Refusals after which the inputs have to be probed again. */
const REPROBE = new Set(["mcp_marketplace_probe_required", "mcp_marketplace_name_taken", "mcp_marketplace_install_failed", "mcp_marketplace_grants_invalid", "mcp_marketplace_plan_changed", "mcp_marketplace_invalid_draft"]);

const RESERVED = new Set(["cortex", "coordinator", "worker"]);
const NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
const ARG = /^[A-Za-z0-9._\-/:+]+$/;
const bytes = (text: string) => new TextEncoder().encode(text).length;
const key = (id: CatalogId) => `${id.name}@${id.version}`;
/** A name for the list from the record's: its last part, in the characters a server name may use. */
export const suggestName = (record: string) => (record.split("/").at(-1) ?? record).replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^[^A-Za-z0-9]+/, "").slice(0, 64) || "server";
const DOCKER_CHOICES: Record<string, readonly string[]> = { "--log-level": ["debug", "info", "warn", "error"], "--log-format": ["text", "json"] };
const NUMBER = /^\+?(\d+\.?\d*|\.\d+)([eE]\+?-?\d+)?$/;
const choicesFor = (arg: CatalogArgument, docker: boolean) => docker && arg.name != null && Object.hasOwn(DOCKER_CHOICES, arg.name) ? DOCKER_CHOICES[arg.name] : null;
export function argumentProblem(arg: CatalogArgument, value: string, docker = false): string | null {
  if (!value) return arg.required ? "Required." : null;
  if (bytes(value) > 1024) return "At most 1,024 bytes.";
  if (value.startsWith("-")) return "Cannot start with a dash.";
  if (!ARG.test(value)) return "Use only letters, digits and . _ - / : +";
  if (arg.format === "filepath" && !value.startsWith("/")) return "Enter an absolute path, starting with /.";
  if (arg.format === "number" && (!NUMBER.test(value) || !Number.isFinite(Number(value)))) return "Enter a decimal number such as 12 or 1.5.";
  const choices = choicesFor(arg, docker);
  if (choices && !choices.includes(value)) return `Use one of: ${choices.join(", ")}.`;
  if (arg.format === "boolean" && value !== "true" && value !== "false") return "Enter true or false.";
  return null;
}
const REGISTRY: Record<string, string> = { npm: "npm", pypi: "PyPI", oci: "Docker" };
const HINTS: Record<string, string> = { read: "Server says: read-only", destructive: "Server says: destructive" };
const argLabel = (a: CatalogArgument) => a.name ?? `Argument ${a.index + 1}`;

// A port owns one machine registry. Keep only the target and its outcome here,
// never the probe, form values or grants. Route changes dispose the form, not the port.
type Attempt = { name: string; busy: boolean; answer?: Answer<InstallResult> };
const installs = new WeakMap<MarketplacePort, ReturnType<typeof createSignal<Attempt | null>>>();
function installState(port: MarketplacePort) {
  let state = installs.get(port);
  if (!state) { state = createSignal<Attempt | null>(null); installs.set(port, state); }
  return state;
}
function outstanding(state: Attempt | null | undefined) {
  const answer = state?.answer;
  return state?.busy || (answer && !answer.ok && (answer.reconciled === "unread" || answer.reconciled === "occupied"));
}

/** The catalog tab: search, a card, and the install wizard of one of its packages. */
export function Catalog(props: { taken: () => string[]; dirty: () => boolean }) {
  const ws = useWs(), readOnly = useReadOnly();
  const mp = () => ws.store.marketplace;
  const m = () => ws.machine();
  const attempt = () => mp() && installState(mp()!)[0]();
  let mounted = true;
  const servers = () => ws.go(orchTo(m().id, "tools"));
  const check = async () => {
    const port = mp(), held = attempt();
    if (!port || !held || held.busy || !outstanding(held) || !held.answer || held.answer.ok) return;
    const [, set] = installState(port);
    set({ ...held, busy: true });
    const answer = await port.reconcile(held.name, held.answer.saved);
    set({ name: held.name, busy: false, answer });
    if (mounted && answer.ok) servers();
  };
  const [query, setQuery] = createSignal("");
  const [shown, setShown] = createSignal<{ query: string; cards: CatalogSummary[]; next: string | null } | null>(null);
  const [searching, setSearching] = createSignal<"first" | "more" | null>(null);
  const [searchError, setSearchError] = createSignal<string | null>(null);
  // Each search and each card read has its number: an answer for an older one is dropped.
  let searchSeq = 0, cardSeq = 0;
  const search = async (more: boolean) => {
    const port = mp(), held = shown();
    if (!port || (more && !held?.next)) return;
    // The next page repeats the query that returned its cursor, whatever the field says now.
    const q = more ? held!.query : query().trim();
    const problem = queryProblem(q);
    if (problem) { ++searchSeq; setSearching(null); setSearchError(problem); return; }
    const id = ++searchSeq;
    setSearching(more ? "more" : "first"); setSearchError(null);
    const r = await port.search({ ...(q ? { query: q } : {}), ...(more ? { cursor: held!.next! } : {}), limit: 30 });
    if (id !== searchSeq) return;
    setSearching(null);
    if (!r.ok) { setSearchError(words(r)); return; }
    if (more) {
      const seen = new Set(held!.cards.map(c => key(c.id)));
      setShown({ query: q, cards: [...held!.cards, ...r.value.cards.filter(c => !seen.has(key(c.id)))], next: r.value.nextCursor });
    } else setShown({ query: q, cards: r.value.cards, next: r.value.nextCursor });
  };
  const edit = (text: string) => { setQuery(text); setSearchError(null); if (searching() === "first") { ++searchSeq; setSearching(null); } };

  const [opened, setOpened] = createSignal<CatalogId | null>(null);
  const [card, setCard] = createSignal<{ card?: CatalogCard; error?: string }>({});
  const [installing, setInstalling] = createSignal<number | null>(null);
  const open = async (id: CatalogId) => {
    const port = mp();
    if (!port) return;
    const n = ++cardSeq;
    setOpened(id); setCard({}); setInstalling(null);
    const r = await port.card(id);
    if (n !== cardSeq) return;
    setCard(r.ok ? { card: r.value } : { error: words(r) });
  };
  const close = () => { ++cardSeq; setOpened(null); setCard({}); setInstalling(null); };
  const installOff = () => !mp()?.local || m().kind === "remote" ? REMOTE_REFUSED : readOnly();
  onCleanup(() => { mounted = false; ++searchSeq; ++cardSeq; });

  return <Show when={mp()} fallback={<div class="surface ws-empty">{workspaceCopy("mcpCatalogUnavailable")}</div>}>{port => <>
    <p class="set-grp-lead">{workspaceCopy("mcpCatalogLead")}</p>
    <Show when={attempt()}>{held => <>
      <Show when={held().busy}><div class="note-box plain" role="status"><I n="refresh" s={14} class="spin ws-wait" /><span>{held().answer ? "Checking the list…" : "Installing…"} {held().name}</span></div></Show>
      <Show when={held().answer}>{result => {
        const refusal = () => { const r = result(); return r.ok ? null : r; };
        return <Show when={refusal()} fallback={<div class="note-box plain" role="status">{held().name} was installed.</div>}>{e =>
          <div class="note-box bad" role="alert" data-install-error={e().code}><I n="x-circle" s={14} /><span>{held().name}: {words(e())}</span>
            <Show when={outstanding(held())}><button class="btn btn-line btn-sm" disabled={held().busy} onClick={() => void check()}>Check the list again</button></Show>
            <Show when={e().reconciled === "occupied"}><button class="btn btn-line btn-sm" disabled={held().busy} onClick={() => { if (!held().busy) { installState(port())[1](null); servers(); } }}>Open the server list</button></Show>
          </div>}</Show>;
      }}</Show>
    </>}</Show>
    <Show when={opened()} fallback={<>
      <div class="ws-mtool">
        <input class="inp ws-filter" aria-label={workspaceCopy("mcpCatalogSearch")} placeholder={workspaceCopy("mcpCatalogSearch")} value={query()} onInput={e => edit(e.currentTarget.value)} onKeyDown={e => { if (e.key === "Enter") { e.preventDefault(); void search(false); } }} />
        <button class="btn btn-primary btn-sm" onClick={() => void search(false)}>{workspaceCopy("mcpCatalogFind")}</button>
      </div>
      <Show when={searching() === "first"}><div class="note-box plain" role="status"><I n="refresh" s={14} class="spin ws-wait" /><span>Searching the catalog…</span></div></Show>
      <Show when={searchError()}>{e => <div class="note-box bad" role="alert"><I n="x-circle" s={14} /><span>{e()}</span></div>}</Show>
      <Show when={shown()} fallback={<Show when={!searching()}><div class="surface ws-empty">{workspaceCopy("mcpCatalogStart")}</div></Show>}>{page =>
        <>
          <Show when={page().cards.length > 0} fallback={<Show when={!page().next}><div class="surface ws-empty">{workspaceCopy("mcpCatalogNone")}</div></Show>}>
          <div class="surface" data-catalog-results=""><Keyed each={page().cards} by={c => key(c.id)}>{c =>
            <Srow t={c().title ?? c().id.name} d={<><span>{c().description}</span> <span class="mono">{c().id.name} {c().id.version}</span></>}>
              <button class="btn btn-line btn-sm" aria-label={`Open ${c().title ?? c().id.name}`} onClick={() => void open(c().id)}>Open</button>
            </Srow>}</Keyed></div>
          </Show>
          {/* A continuation cursor is offered whatever this page held: an empty page can be followed by a full one. */}
          <Show when={page().next}><div><button class="btn btn-line btn-sm" aria-disabled={searching() ? "true" : undefined} data-why={searching() ? "Reading the next page" : undefined} onClick={() => { if (!searching()) void search(true); }}>{workspaceCopy("mcpCatalogMore")}</button></div></Show>
          <Show when={searching() === "more"}><div class="note-box plain" role="status"><I n="refresh" s={14} class="spin ws-wait" /><span>Reading the next page…</span></div></Show>
        </>}
      </Show>
    </>}>{id => <>
      <div class="row ws-gap4"><button class="btn btn-line btn-sm" onClick={close}>Back to results</button></div>
      <Switch fallback={<div class="note-box plain" role="status"><I n="refresh" s={14} class="spin ws-wait" /><span>Reading the catalog card…</span></div>}>
        <Match when={card().error}>{e => <>
          <div class="note-box bad" role="alert"><I n="x-circle" s={14} /><span>{e()}</span></div>
          <div><button class="btn btn-line btn-sm" onClick={() => void open(id())}>Read again</button></div>
        </>}</Match>
        <Match when={card().card}>{c => <>
          <SetH title={c().title ?? c().id.name} />
          <p class="set-grp-lead">{c().description}</p>
          <p class="cap muted mono">{c().id.name} {c().id.version}</p>
          <Show when={c().unavailableReason}>{r => <div class="note-box" role="status" data-card-reason={r()}><I n="lock" s={14} /><span>{reasonWords(r(), CARD_REASONS)}</span></div>}</Show>
          <Show when={installing() === null} fallback={<For each={c().packages.filter(r => r.plan && r.index === installing())}>{row =>
            <Wizard card={c()} index={row.index} plan={row.plan!} port={port()} taken={props.taken} dirty={props.dirty} off={installOff}
              onCancel={() => setInstalling(null)} onReload={() => void open(id())} onInstalled={servers} />}</For>}>
            <Show when={c().packages.length > 0}>
              <SetH title="Packages" />
              <div class="surface"><For each={c().packages}>{row => <Show when={row.plan} fallback={
                <Srow t={`Package ${row.index + 1}`} d={reasonWords(row.unavailableReason!, ROW_REASONS)}><span class="cap muted" data-row-reason={row.unavailableReason}>Cannot be installed</span></Srow>}>{plan =>
                <Srow t={`${REGISTRY[plan().package.registryType] ?? plan().package.registryType} ${plan().package.identifier}${plan().package.version === null ? "" : ` ${plan().package.version}`}`} d={<span class="mono">{plan().entry.command} {plan().entry.args.join(" ")}</span>}>
                  <button class="btn btn-primary btn-sm" aria-label={`Install package ${row.index + 1}`} aria-disabled={installOff() ? "true" : undefined} data-why={installOff()} onClick={() => { if (!installOff()) setInstalling(row.index); }}>{workspaceCopy("mcpCatalogInstall")}</button>
                </Srow>}</Show>}</For></div>
            </Show>
          </Show>
        </>}</Match>
      </Switch>
    </>}</Show>
  </>}</Show>;
}

type Proof = { draft: ProbeDraft; result: ProbeResult; expiresAt: number };
/**
 * One package, from inputs to an installed entry. Values live only in this component while it is open: nothing is put in
 * a settings draft, in storage or in a log, and every edit drops the probe, because its proof is bound to the exact inputs.
 */
function Wizard(props: { card: CatalogCard; index: number; plan: CatalogPlan; port: MarketplacePort; taken: () => string[]; dirty: () => boolean; off: () => string | undefined; onCancel: () => void; onReload: () => void; onInstalled: (name: string) => void }) {
  const ws = useWs();
  const plan = props.plan;
  const docker = plan.package.registryType === "oci" || plan.requiresNone;
  const envNames = Object.keys(plan.environment).sort();
  const open = plan.arguments.filter(a => a.value === null);
  const literal = plan.arguments.filter(a => a.value !== null);
  const [name, setName] = createSignal(suggestName(props.card.id.name));
  const [env, setEnv] = createSignal<Record<string, string>>({});
  const [args, setArgs] = createSignal<Record<string, string>>({});
  const [isolation, setIsolation] = createSignal<Isolation>(plan.requiresNone || !plan.isolationChoices.includes("contained") ? "none" : "contained");
  const [consent, setConsent] = createSignal(false);
  const [phase, setPhase] = createSignal<"inputs" | "probing" | "tools" | "installing">("inputs");
  const [proof, setProof] = createSignal<Proof | null>(null);
  const [probeError, setProbeError] = createSignal<Refused | null>(null);
  const [note, setNote] = createSignal("");
  const [allowed, setAllowed] = createSignal<string[]>([]);
  const [readOnly, setReadOnly] = createSignal<string[]>([]);
  const [allowedOk, setAllowedOk] = createSignal(false);
  const [readOnlyOk, setReadOnlyOk] = createSignal(false);
  const revision = () => registryToken(ws.machine().config);
  createEffect(on(revision, () => { setAllowedOk(false); setReadOnlyOk(false); }, { defer: true }));
  const [installError, setInstallError] = createSignal<Refused | null>(null);
  const [attempt, setAttempt] = installState(props.port);
  const pending = () => outstanding(attempt());
  createEffect(on(attempt, state => {
    setAllowedOk(false); setReadOnlyOk(false);
    const r = state?.answer;
    if (r && !r.ok && r.reconciled === "occupied") {
      setProof(null); setEnv({}); setArgs({}); setPhase("inputs");
    }
  }, { defer: true }));
  let probeSeq = 0, alive = true;
  onCleanup(() => { alive = false; ++probeSeq; setEnv({}); setArgs({}); setProof(null); });

  const busy = () => phase() === "probing" || phase() === "installing";
  /** Any change of an input: the probe was of other inputs, so it and every grant chosen from it go. */
  const invalidate = () => {
    ++probeSeq;
    // Keep any outstanding list check, including its target name, through input edits.
    setProof(null); setProbeError(null); setInstallError(null); setNote("");
    setAllowed([]); setReadOnly([]); setAllowedOk(false); setReadOnlyOk(false);
    setPhase("inputs");
  };
  const setEnvValue = (n: string, v: string) => { setEnv(e => ({ ...e, [n]: v })); invalidate(); };
  const multiline = (v: string) => /[\r\n]/.test(v);
  const singleLine = (n: string) => {
    const v = own(env(), n) ?? "";
    return multiline(v) ? "" : v;
  };
  const acceptMultiline = (event: Event, n: string, v: string | undefined) => {
    if (v === undefined || !multiline(v)) return;
    // Text and password inputs strip line breaks. Take the whole value from
    // the paste/drop event and keep it in the draft, never in a DOM control.
    event.preventDefault();
    if (!busy()) setEnvValue(n, v);
  };
  const setArgValue = (i: number, v: string) => { setArgs(a => ({ ...a, [String(i)]: v })); invalidate(); };

  const problems = createMemo(() => {
    // `missing` marks a value not entered yet: the probe button says so, the field stays quiet until something is typed.
    const out: { path: string; message: string; missing?: true }[] = [], n = name(), values = env(), given = args();
    if (!NAME.test(n)) out.push({ path: "name", message: "Use 1 to 64 letters, digits, dots, dashes or underscores, starting with a letter or digit." });
    else if (RESERVED.has(n)) out.push({ path: "name", message: "This name is reserved. Choose another." });
    else if (props.taken().includes(n)) out.push({ path: "name", message: "A server with this name is already in the list. Choose another." });
    for (const e of envNames) {
      const v = own(values, e) ?? "", d = plan.environment[e];
      if (!v) { if (d.required) out.push({ path: `env.${e}`, message: `Enter ${e}.`, missing: true }); continue; }
      if (v.includes("\u0000")) out.push({ path: `env.${e}`, message: "Cannot contain a NUL character." });
      else if (bytes(v) > 16384) out.push({ path: `env.${e}`, message: "At most 16,384 bytes." });
      else if (n.includes(v) || Object.values(given).some(a => a.includes(v))) out.push({ path: `env.${e}`, message: "Do not reuse this value in the server name or an argument." });
    }
    for (const a of open) { const p = argumentProblem(a, own(given, String(a.index)) ?? "", docker); if (p) out.push(p === "Required." ? { path: `arg.${a.index}`, message: `Enter ${argLabel(a)}.`, missing: true } : { path: `arg.${a.index}`, message: p }); }
    return out;
  });
  const shown = (path: string) => problems().find(p => p.path === path && !p.missing)?.message;
  const needsConsent = () => isolation() === "none" && plan.noneRequiresConsent;
  const probeOff = () => props.off() ?? (pending() ? "Check the server list first" : undefined) ?? problems()[0]?.message ?? (needsConsent() && !consent() ? "Confirm running without the sandbox first" : undefined);
  const draft = (): ProbeDraft => ({
    id: { name: props.card.id.name, version: props.card.id.version }, packageIndex: props.index,
    package: { ...plan.package }, planRevision: plan.planRevision, serverName: name(), isolation: isolation(),
    noneConfirmed: isolation() === "none" && consent(),
    environment: Object.fromEntries(Object.entries(env()).filter(([n, v]) => v !== "" && envNames.includes(n))),
    arguments: Object.fromEntries(Object.entries(args()).filter(([i, v]) => v !== "" && open.some(a => String(a.index) === i))),
  });
  const probe = async () => {
    if (probeOff() || busy()) return;
    const sent = draft(), n = ++probeSeq;
    setPhase("probing"); setProbeError(null); setInstallError(null); setNote(""); setProof(null);
    const r = await props.port.probe(sent);
    if (!alive || n !== probeSeq) return;
    if (!r.ok) { setProbeError(r); setPhase("inputs"); return; }
    // Both grant lists start empty, whatever the server's hints say.
    setAllowed([]); setReadOnly([]); setAllowedOk(false); setReadOnlyOk(false);
    setProof({ draft: sent, result: r.value, expiresAt: Date.now() + r.value.expiresInSeconds * 1000 });
    setPhase("tools");
  };
  const dismiss = () => { ++probeSeq; setPhase("inputs"); setNote("Stopped waiting. The machine still finishes that probe and cleans it up; nothing was installed."); };

  const tools = () => proof()?.result.tools ?? [];
  const ordered = (names: string[]) => tools().map(t => t.name).filter(t => names.includes(t));
  const allow = (tool: string, on: boolean) => {
    setAllowed(a => on ? [...a.filter(x => x !== tool), tool] : a.filter(x => x !== tool));
    if (!on) setReadOnly(r => r.filter(x => x !== tool));
    setAllowedOk(false); setReadOnlyOk(false); setInstallError(null);
  };
  const markRead = (tool: string, on: boolean) => {
    if (on && !allowed().includes(tool)) return;
    setReadOnly(r => on ? [...r.filter(x => x !== tool), tool] : r.filter(x => x !== tool));
    setReadOnlyOk(false); setInstallError(null);
  };
  const installOff = () => props.off()
    ?? (props.dirty() ? "Save or discard your unsaved MCP server changes first: the install writes the same list" : undefined)
    ?? (pending() ? "Check the server list first" : undefined)
    ?? (!revision() ? WORDS.registry_revision_unknown : undefined)
    ?? (allowed().length === 0 ? "Allow at least one tool first" : undefined)
    ?? (!allowedOk() ? "Confirm the allowed tools first" : undefined)
    ?? (!readOnlyOk() ? "Confirm the read-only tools first" : undefined);
  const settle = (r: Answer<InstallResult>, serverName: string) => {
    // Publish before checking the form lifetime: a reply belongs to the machine even after navigation.
    const recover = !r.ok && (r.reconciled === "unread" || r.reconciled === "occupied");
    setAttempt(recover || !alive || r.ok ? { name: serverName, busy: false, answer: r } : null);
    if (!alive) return;
    if (r.ok) { setEnv({}); setArgs({}); setProof(null); props.onInstalled(r.value.name); return; }
    if (recover) {
      setInstallError(null); setPhase(proof() ? "tools" : "inputs");
      setAllowedOk(false); setReadOnlyOk(false);
      return;
    }
    if (REPROBE.has(r.code)) { setProof(null); setPhase("inputs"); setProbeError(r); return; }
    setPhase(proof() ? "tools" : "inputs"); setInstallError(r);
    // A confirmation covers one attempt: after a refusal nothing is sent again until the owner confirms again.
    setAllowedOk(false); setReadOnlyOk(false);
  };
  const install = async () => {
    const p = proof();
    if (!p || installOff() || busy()) return;
    if (Date.now() >= p.expiresAt) { setProof(null); setPhase("inputs"); setProbeError({ ok: false, code: "mcp_marketplace_probe_required", message: "" }); return; }
    const request: InstallRequest = { expectedRevision: revision(), draft: p.draft, probeId: p.result.probeId, allowedTools: ordered(allowed()), readOnlyTools: ordered(readOnly()), allowedToolsConfirmed: true, readOnlyToolsConfirmed: true };
    setPhase("installing"); setInstallError(null);
    setAttempt({ name: request.draft.serverName, busy: true });
    settle(await props.port.install(request), request.draft.serverName);
  };
  const hint = (h: ToolHint) => h ? HINTS[h] : "No hint from the server";
  const list = (names: string[]) => names.length > 6 ? `${names.slice(0, 6).join(", ")} and ${names.length - 6} more` : names.join(", ");

  return <div class="ws-catalog-wizard" data-wizard="">
    <SetH title={`Install package ${props.index + 1}`} />
    <div class="surface">
      <Srow t="Package" d={plan.package.identifier}><span class="mono">{REGISTRY[plan.package.registryType] ?? plan.package.registryType} {plan.package.version}</span></Srow>
      <Srow t="Starts with" d={`Needs on your tool path: ${plan.requiredExecutables.join(", ")}. Your values are not shown here.`}><span class="mono ws-wrap">{plan.entry.command} {plan.entry.args.join(" ")}</span></Srow>
      <Srow t="Name in your list" d="Letters, digits, dot, dash or underscore.">
        <input class="inp mono ws-path" aria-label="Server name" value={name()} disabled={busy()} onInput={e => { setName(e.currentTarget.value); invalidate(); }} />
      </Srow>
      <Show when={problems().find(p => p.path === "name")}>{p => <div class="ws-errline"><span class="ws-err" data-problem="">{p().message}</span></div>}</Show>
    </div>
    <Show when={envNames.length > 0}>
      <SetH title="Environment" />
      <p class="set-grp-lead">Paste a multiline value in full to keep its line breaks. Clear it before entering a replacement. Hidden values are not shown, logged or sent from a phone. After install they are stored only in the machine's private server list.</p>
      <div class="surface"><For each={envNames}>{n => <div class="ws-pad ws-fld">
        <span class="lab"><span class="mono">{n}</span> <span class="cap muted">{plan.environment[n].required ? "Required" : "Optional"}{plan.environment[n].secret ? ", hidden" : ""}</span></span>
        <Show when={multiline(own(env(), n) ?? "")} fallback={
          <input class="inp mono" type={plan.environment[n].secret ? "password" : "text"} autocomplete="off" spellcheck={false}
            aria-label={`Value of ${n}`} value={singleLine(n)} disabled={busy()}
            onInput={e => setEnvValue(n, e.currentTarget.value)}
            onPaste={e => acceptMultiline(e, n, e.clipboardData?.getData("text/plain"))}
            onDrop={e => acceptMultiline(e, n, e.dataTransfer?.getData("text/plain"))} />
        }>
          <div class="row">
            <span role="status">Multiline value set (not displayed)</span>
            <button class="btn btn-line btn-sm" type="button" aria-label={`Clear ${n}`} disabled={busy()} onClick={() => setEnvValue(n, "")}>Clear</button>
          </div>
        </Show>
        <Show when={shown(`env.${n}`)}>{p => <span class="ws-err" data-problem="">{p()}</span>}</Show>
      </div>}</For></div>
    </Show>
    <Show when={open.length + literal.length > 0}>
      <SetH title="Arguments" />
      <div class="surface">
        <For each={literal}>{a => <Srow t={argLabel(a)} d="Set by the catalog."><span class="mono">{a.value}</span></Srow>}</For>
        <For each={open}>{a => <div class="ws-pad ws-fld">
          <span class="lab"><span class="mono">{argLabel(a)}</span> <span class="cap muted">{a.required ? "Required" : "Optional"}, {choicesFor(a, docker) ? `one of ${choicesFor(a, docker)!.join(", ")}` : a.format === "filepath" ? "absolute path" : a.format === "boolean" ? "true or false" : a.format}. Not hidden: never put a secret here.</span></span>
          <input class="inp mono" autocomplete="off" spellcheck={false} aria-label={`Argument ${argLabel(a)}`} value={own(args(), String(a.index)) ?? ""} disabled={busy()} onInput={e => setArgValue(a.index, e.currentTarget.value)} />
          <Show when={shown(`arg.${a.index}`)}>{p => <span class="ws-err" data-problem="">{p()}</span>}</Show>
        </div>}</For>
      </div>
    </Show>
    <SetH title="Isolation" />
    <div class="surface">
      <Srow t="Where it runs" d={isolation() === "contained" ? "In the sandbox: files are limited to the package's private cache. The network is not limited." : docker ? "Docker servers run only without the sandbox: Docker and the container act with your rights." : "Without the sandbox, the server runs as you, with your full user rights."}>
        <Seg label="Where it runs" value={isolation()} disabled={busy() ? "Wait for the current step to finish" : undefined} options={[
          { id: "contained", label: "In the sandbox", off: plan.isolationChoices.includes("contained") ? undefined : "Docker servers run only without the sandbox" },
          { id: "none", label: "Without the sandbox", off: plan.isolationChoices.includes("none") ? undefined : "This package runs only in the sandbox" },
        ] as const} onChange={x => { setIsolation(x); setConsent(false); invalidate(); }} />
      </Srow>
      <Show when={needsConsent()}>
        <Srow t="Run without the sandbox" d={docker ? "I understand that this server runs through Docker without the sandbox, with my rights and outside any containment." : "I understand that this server runs without the sandbox, as me, and can read and change my files."}>
          <label class="ws-check"><Chk label="Run without the sandbox" checked={consent()} disabled={busy() ? "Wait for the current step to finish" : undefined} onChange={on => { setConsent(on); invalidate(); }} /><span>I agree</span></label>
        </Srow>
      </Show>
    </div>

    <SetH title="Probe" />
    <div class="surface ws-pad ws-connect" data-probe="">
      <Switch>
        <Match when={phase() === "probing"}><div class="row" role="status"><I n="refresh" s={14} class="spin ws-wait" /><span>Starting the server and listing its tools… A first start can take up to two minutes.</span><span class="ws-push"></span><button class="btn btn-line btn-sm" onClick={dismiss}>Stop waiting</button></div></Match>
        <Match when={proof()}>{p => <div class="row"><span class="st st-ok"><I n="check-circle" s={12} />Probed</span><span class="tnum">{p().result.tools.length} {p().result.tools.length === 1 ? "tool" : "tools"}</span><span class="cap muted">Choose what to grant within ten minutes, or probe again.</span></div>}</Match>
        <Match when={true}><p>Starts the server once under the chosen isolation and lists its tools. It calls none of them and saves nothing.</p></Match>
      </Switch>
      <Show when={probeError()}>{e => <div class="note-box bad" role="alert" data-probe-error={e().code}><I n="x-circle" s={14} /><span>{words(e())}<Show when={e().code === "mcp_marketplace_executable_missing"}> Install what is missing ({plan.requiredExecutables.join(", ")}), then probe again.</Show><Show when={e().message && DETAIL.has(e().code)}><span class="cap muted"> {e().message}</span></Show></span></div>}</Show>
      <Show when={note()}><div class="cap muted" role="status">{note()}</div></Show>
      <div class="row ws-gap4">
        <Show when={phase() !== "probing"}><button class="btn btn-primary btn-sm" aria-disabled={probeOff() || busy() ? "true" : undefined} data-why={probeOff() ?? (busy() ? "Wait for the current step to finish" : undefined)} onClick={() => void probe()}>{proof() || probeError() ? "Probe again" : "Probe"}</button></Show>
        <Show when={probeError()?.code === "mcp_marketplace_plan_changed"}><button class="btn btn-line btn-sm" onClick={props.onReload}>Read the card again</button></Show>
      </div>
    </div>

    <Show when={proof()}>{p => <>
      <SetH title="Tool access" />
      <p class="set-grp-lead">Nothing is granted until you tick it. Hints come from the server and are only claims: they never tick anything.</p>
      <div class="surface" data-grants=""><Keyed each={p().result.tools} by={t => t.name}>{t =>
        <Srow t={<span class="mono">{t().name}</span>} d={<span class={t().hint === "destructive" ? "st-warn" : undefined} data-hint={t().hint ?? "none"}>{hint(t().hint)}</span>}>
          <label class="ws-check"><Chk label={`Allow ${t().name}`} checked={allowed().includes(t().name)} disabled={busy() ? "Wait for the install to finish" : undefined} onChange={on => allow(t().name, on)} /><span>Allowed</span></label>
          <label class="ws-check"><Chk label={`${t().name} read-only`} checked={readOnly().includes(t().name)} disabled={busy() ? "Wait for the install to finish" : allowed().includes(t().name) ? undefined : "Allow it first"} onChange={on => markRead(t().name, on)} /><span>Read-only</span></label>
        </Srow>}</Keyed></div>
      <div class="surface">
        <Srow t="Allowed tools" d={allowed().length ? `Writing workers get ${allowed().length}: ${list(ordered(allowed()))}.` : "None allowed yet."}>
          <label class="ws-check"><Chk label="Confirm the allowed tools" checked={allowedOk()} disabled={busy() ? "Wait for the install to finish" : allowed().length ? undefined : "Allow at least one tool first"} onChange={setAllowedOk} /><span>Confirm</span></label>
        </Srow>
        <Srow t="Read-only tools" d={readOnly().length ? `The coordinator and read-only roles get ${readOnly().length}: ${list(ordered(readOnly()))}.` : "None: the coordinator and read-only roles get no tool of this server."}>
          <label class="ws-check"><Chk label="Confirm the read-only tools" checked={readOnlyOk()} disabled={busy() ? "Wait for the install to finish" : allowed().length ? undefined : "Allow at least one tool first"} onChange={setReadOnlyOk} /><span>Confirm</span></label>
        </Srow>
      </div>
    </>}</Show>
    <Show when={installError()}>{e => <div class="note-box bad" role="alert" data-install-error={e().code}><I n="x-circle" s={14} /><span>{words(e())}</span></div>}</Show>
    <ActionBar class="ws-form-f" hint="After the install it is an ordinary server: change its tools under Servers at any time.">
      <button class="btn btn-line" aria-disabled={busy() ? "true" : undefined} data-why={busy() ? "Wait for the current step to finish" : undefined} onClick={() => { if (!busy()) props.onCancel(); }}>Cancel</button>
      <button class="btn btn-primary" aria-disabled={!proof() || installOff() || busy() ? "true" : undefined} data-why={!proof() ? "Probe the server first" : installOff() ?? (busy() ? "Wait for the current step to finish" : undefined)} onClick={() => void install()}>Install</button>
    </ActionBar>
  </div>;
}
