import type { MachineConfig, McpServer } from "@cortex/workspace-domain";

/**
 * The MCP Marketplace (`mcp-marketplace-api` v1): search and read catalog cards anywhere, probe and install only on the
 * computer itself. Nothing here keeps a draft: environment values pass through `probe` and `install` once and are never
 * logged, stored or sent from a paired device (both refuse before anything is transmitted there).
 */
export const MARKETPLACE_OPS = {
  search: "config.mcp.marketplace.search",
  card: "config.mcp.marketplace.card",
  probe: "config.mcp.marketplace.probe",
  install: "config.mcp.marketplace.install",
} as const;
export type MarketplaceOp = typeof MARKETPLACE_OPS[keyof typeof MARKETPLACE_OPS];

export type CatalogId = { name: string; version: string };
export type CatalogSummary = { id: CatalogId; title: string | null; description: string };
export type SearchPage = { cards: CatalogSummary[]; nextCursor: string | null };
export type CatalogPackage = { registryType: string; identifier: string; version: string | null };
export type ArgumentFormat = "string" | "filepath" | "number" | "boolean";
/** `repeated`: a catalog-repeatable positional directory; the service accepts exactly one owner value, only in the sandbox, as a read-only grant. */
export type CatalogArgument = { index: number; name: string | null; required: boolean; format: ArgumentFormat; value: string | null; repeated?: boolean };
export type Isolation = "contained" | "none";
export type CatalogPlan = {
  planRevision: string; package: CatalogPackage;
  entry: { command: string; args: string[]; env: Record<string, string> };
  environment: Record<string, { required: boolean; secret: boolean }>;
  arguments: CatalogArgument[];
  missingInputs: { environment: string[]; arguments: number[] };
  requiredExecutables: string[]; cacheEnv: string | null;
  isolationChoices: Isolation[]; noneRequiresConsent: boolean; requiresNone: boolean;
};
export type CatalogRow = { index: number; plan: CatalogPlan; unavailableReason?: undefined } | { index: number; unavailableReason: string; plan?: undefined };
export type CatalogCard = CatalogSummary & { unavailableReason: string | null; packages: CatalogRow[] };
export type ProbeDraft = {
  id: CatalogId; packageIndex: number; package: CatalogPackage; planRevision: string; serverName: string;
  isolation: Isolation; noneConfirmed: boolean; environment: Record<string, string>; arguments: Record<string, string>;
};
export type ToolHint = "read" | "destructive" | null;
export type ProbeResult = { probeId: string; expiresInSeconds: number; tools: { name: string; hint: ToolHint }[] };
export type InstallRequest = { expectedRevision: string | null; draft: ProbeDraft; probeId: string; allowedTools: string[]; readOnlyTools: string[]; allowedToolsConfirmed: boolean; readOnlyToolsConfirmed: boolean };
export type InstallResult = { name: string; revision: string; changed: boolean };
/** What reading the registry after an unknown install outcome found under the server's name. */
export type Reconciled = "occupied" | "absent" | "unread";
export type Refused = { ok: false; code: string; message: string; lost?: true; reconciled?: Reconciled; saved?: InstallResult };
export type Answer<T> = { ok: true; value: T } | Refused;

export interface MarketplacePort {
  /** False on a paired device: probe and install are refused here before anything is sent. */
  readonly local: boolean;
  search(params: { query?: string; cursor?: string; limit?: number }): Promise<Answer<SearchPage>>;
  card(id: CatalogId): Promise<Answer<CatalogCard>>;
  probe(draft: ProbeDraft): Promise<Answer<ProbeResult>>;
  /** Sends the exact probed draft with the registry revision the screen was read at, once. Never retried by itself. */
  install(request: InstallRequest): Promise<Answer<InstallResult>>;
  /** Reads the registry again and says whether the name is occupied, without inferring identity; the screen is refreshed by the same read. */
  reconcile(name: string, saved?: InstallResult): Promise<Answer<InstallResult>>;
}

export type MarketplaceDeps = {
  /** One `machine.call` request with `{op, params}`; resolves with the raw `{ok, result | code, message}` reply. */
  call: (op: MarketplaceOp, params: unknown) => Promise<unknown>;
  online: () => boolean;
  local: boolean;
  /** Reads the settings again, refreshes the screen and returns the observed machine servers, or rejects if unread. */
  reread: () => Promise<{ servers: McpServer[] }>;
};

const bytes = (text: string) => new TextEncoder().encode(text).length;
// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f]/;
const HEX64 = /^[0-9a-f]{64}$/;
export const TOKEN = /^(absent|sha256:[0-9a-f]{64})$/;
/** Keep the full wire token on the list's own snapshot, not in a last-read cache.
 * Only a successfully read MCP file yields a hash. With an aggregate settings error,
 * "absent" could be the fallback for an unread MCP surface rather than a missing file. */
export function registrySnapshot(config: MachineConfig, token: unknown) {
  const servers = config.surfaces?.mcp_servers;
  const valid = typeof token === "string" && TOKEN.test(token)
    && Array.isArray(servers) && servers.every(s => s && typeof s.name === "string" && s.name.length > 0)
    && (token !== "absent" || (config.unavailable === null && servers.length === 0))
    // Settings exposes the first 12 hex digits as its numeric revision (zero for "absent").
    && config.revisions?.mcp_servers === (token === "absent" ? 0 : parseInt(token.slice(7, 19), 16));
  return { ...config, mcpRegistryToken: valid ? token : null };
}
export function registryToken(config?: MachineConfig & { mcpRegistryToken?: string | null }) {
  return config?.mcpRegistryToken ?? null;
}
/** Why a query cannot be searched, or null. An empty query lists the latest servers. */
export function queryProblem(query: string): string | null {
  const q = query.trim();
  if (!q) return null;
  if (CONTROL.test(q)) return "Remove control characters from the search.";
  if ([...q].length < 3) return "Type at least 3 characters.";
  if (bytes(q) > 256) return "The search is too long.";
  return null;
}
const supportedRegistry = (type: unknown) => type === "npm" || type === "pypi";
const unsupportedPackage = () => refused("mcp_marketplace_plan_changed", "This package is no longer available for Marketplace installation. Reload the card.");

export function availableCatalogCard(card: CatalogCard): CatalogCard {
  const packages = card.packages.map(row => row.plan && !supportedRegistry(row.plan.package.registryType)
    ? { index: row.index, unavailableReason: "unsupported_registry" } : row);
  return { ...card, packages, unavailableReason: packages.length && !packages.some(row => row.plan)
    ? "no_supported_package" : card.unavailableReason };
}

export const REMOTE_REFUSED = "Probing and installing run only in the desktop app on the computer itself.";
const refused = (code: string, message: string, extra: Partial<Refused> = {}): Refused => ({ ok: false, code, message, ...extra });

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
const str = (v: unknown): v is string => typeof v === "string";
const isId = (v: unknown): v is CatalogId => isObj(v) && str(v.name) && str(v.version);
function summary(v: unknown): CatalogSummary | null {
  if (!isObj(v) || !isId(v.id)) return null;
  // The service sends a missing title as null.
  const { title, description } = v;
  if (!(title === null || title === undefined || str(title)) || !(description === undefined || str(description))) return null;
  return { id: { name: v.id.name, version: v.id.version }, title: str(title) ? title : null, description: str(description) ? description : "" };
}
function plan(v: unknown): CatalogPlan | null {
  if (!isObj(v) || !str(v.planRevision) || !HEX64.test(v.planRevision) || !isObj(v.package) || !isObj(v.entry) || !str(v.entry.command) || !Array.isArray(v.entry.args)) return null;
  const p = v.package;
  if (!str(p.registryType) || !str(p.identifier) || !str(p.version)) return null;
  // `fromEntries` defines own keys, so a variable named like an object property (`__proto__`, `constructor`) stays an ordinary entry.
  const environment: CatalogPlan["environment"] = Object.fromEntries(Object.entries(isObj(v.environment) ? v.environment : {}).map(([name, d]) => [name, { required: isObj(d) && d.required === true, secret: !isObj(d) || d.secret !== false }]));
  const args = (Array.isArray(v.arguments) ? v.arguments : []).flatMap(a => isObj(a) && typeof a.index === "number" && ["string", "filepath", "number", "boolean"].includes(a.format as string)
    ? [{ index: a.index, name: str(a.name) ? a.name : null, required: a.required === true, format: a.format as ArgumentFormat, value: str(a.value) ? a.value : null, ...(a.repeated === true ? { repeated: true } : {}) }] : []);
  const choices = (Array.isArray(v.isolationChoices) ? v.isolationChoices : []).filter((c): c is Isolation => c === "contained" || c === "none");
  if (!choices.length) return null;
  const missing = isObj(v.missingInputs) ? v.missingInputs : {};
  return {
    planRevision: v.planRevision, package: { registryType: p.registryType, identifier: p.identifier, version: p.version },
    entry: { command: v.entry.command, args: v.entry.args.filter(str), env: {} }, environment, arguments: args,
    missingInputs: { environment: (Array.isArray(missing.environment) ? missing.environment : []).filter(str), arguments: (Array.isArray(missing.arguments) ? missing.arguments : []).filter((n): n is number => typeof n === "number") },
    requiredExecutables: (Array.isArray(v.requiredExecutables) ? v.requiredExecutables : []).filter(str), cacheEnv: str(v.cacheEnv) ? v.cacheEnv : null,
    isolationChoices: choices, noneRequiresConsent: v.noneRequiresConsent !== false, requiresNone: v.requiresNone === true,
  };
}
function card(v: unknown, asked: CatalogId): CatalogCard | null {
  const head = summary(v);
  if (!head || !isObj(v) || head.id.name !== asked.name || head.id.version !== asked.version || !Array.isArray(v.packages)) return null;
  const rows: CatalogRow[] = [];
  for (const row of v.packages) {
    if (!isObj(row) || typeof row.index !== "number") return null;
    // Exactly one of the two: a supported plan, or the reason it cannot be installed.
    if (("plan" in row) === ("unavailableReason" in row)) return null;
    if (str(row.unavailableReason)) { rows.push({ index: row.index, unavailableReason: row.unavailableReason }); continue; }
    if (isObj(row.plan) && isObj(row.plan.package) && str(row.plan.package.registryType) && !supportedRegistry(row.plan.package.registryType)) {
      rows.push({ index: row.index, unavailableReason: "unsupported_registry" });
      continue;
    }
    const p = plan(row.plan);
    if (!p) return null;
    rows.push({ index: row.index, plan: p });
  }
  return availableCatalogCard({ ...head, unavailableReason: str(v.unavailableReason) ? v.unavailableReason : null, packages: rows });
}
function probeResult(v: unknown): ProbeResult | null {
  if (!isObj(v) || !str(v.probeId) || !HEX64.test(v.probeId) || typeof v.expiresInSeconds !== "number" || !Array.isArray(v.tools) || !v.tools.length) return null;
  const tools = v.tools.flatMap(t => isObj(t) && str(t.name) && t.name && (t.hint === "read" || t.hint === "destructive" || t.hint === null || t.hint === undefined) ? [{ name: t.name, hint: (t.hint ?? null) as ToolHint }] : []);
  if (tools.length !== v.tools.length || new Set(tools.map(t => t.name)).size !== tools.length) return null;
  return { probeId: v.probeId, expiresInSeconds: v.expiresInSeconds, tools };
}
const installResult = (v: unknown): InstallResult | null => isObj(v) && str(v.name) && str(v.revision) && typeof v.changed === "boolean" ? { name: v.name, revision: v.revision, changed: v.changed } : null;

export function createMarketplacePort(deps: MarketplaceDeps): MarketplacePort {
  async function send<T>(op: MarketplaceOp, params: unknown, decode: (v: unknown) => T | null): Promise<Answer<T>> {
    if (!deps.online()) return refused("offline", "The machine service is unavailable.");
    let reply: unknown;
    try { reply = await deps.call(op, params); }
    catch (error) {
      // A JSON-RPC error carries only its message. A remote refusal is an answer; anything else says nothing about the outcome.
      const text = error instanceof Error ? error.message : String(error);
      if (text.includes("remote_operation_refused")) return refused("remote_operation_refused", REMOTE_REFUSED);
      return refused("no_answer", "The machine did not answer.", { lost: true });
    }
    if (!isObj(reply)) return refused("no_answer", "The machine did not answer.", { lost: true });
    if (reply.ok !== true && reply.ok !== false) return refused("invalid_response", "The machine answered in an unexpected form.", { lost: true });
    if (reply.ok === false) return refused(str(reply.code) ? reply.code : "refused", str(reply.message) ? reply.message : "The machine refused this request.");
    const value = decode(reply.result);
    return value === null ? refused("invalid_response", "The machine answered in an unexpected form.", { lost: true }) : { ok: true, value };
  }
  async function reconcile(name: string, saved?: InstallResult): Promise<Answer<InstallResult>> {
    let servers: McpServer[];
    try { ({ servers } = await deps.reread()); }
    catch {
      return saved
        ? refused("saved_list_unread", "The install was saved, but the server list could not be read again.", { reconciled: "unread", saved })
        : refused("outcome_unknown", "The install was not confirmed, and the server list could not be read.", { reconciled: "unread" });
    }
    // Only the install receipt confirms a write. Redacted settings have no identity
    // binding even a visibly identical entry to this attempt.
    if (saved) return { ok: true, value: saved };
    if (servers.some(s => s.name === name)) return refused("entry_unconfirmed", "A server with this name is in the list. Review it under Servers.", { reconciled: "occupied" });
    return refused("not_installed", "The install was not confirmed, and the server is not in the list.", { reconciled: "absent" });
  }
  return {
    local: deps.local,
    search(params) {
      const query = params.query?.trim();
      const problem = queryProblem(query ?? "");
      if (problem) return Promise.resolve(refused("mcp_marketplace_invalid_request", problem));
      if (params.cursor !== undefined && (!params.cursor || bytes(params.cursor) > 2048)) return Promise.resolve(refused("mcp_marketplace_invalid_request", "This page can no longer be read. Search again."));
      const message = { ...(query ? { query } : {}), ...(params.cursor ? { cursor: params.cursor } : {}), limit: Math.min(100, Math.max(1, params.limit ?? 30)) };
      return send(MARKETPLACE_OPS.search, message, v => {
        if (!isObj(v) || !Array.isArray(v.cards) || !(v.nextCursor === null || str(v.nextCursor))) return null;
        const cards = v.cards.map(summary);
        return cards.every(Boolean) ? { cards: cards as CatalogSummary[], nextCursor: v.nextCursor as string | null } : null;
      });
    },
    card(id) { return send(MARKETPLACE_OPS.card, { id: { name: id.name, version: id.version } }, v => card(v, id)); },
    probe(draft) {
      if (!deps.local) return Promise.resolve(refused("remote_operation_refused", REMOTE_REFUSED));
      if (!supportedRegistry(draft.package.registryType)) return Promise.resolve(unsupportedPackage());
      return send(MARKETPLACE_OPS.probe, { draft }, probeResult);
    },
    async install(request) {
      if (!deps.local) return refused("remote_operation_refused", REMOTE_REFUSED);
      if (!supportedRegistry(request.draft.package.registryType)) return unsupportedPackage();
      const token = request.expectedRevision;
      if (!str(token) || !TOKEN.test(token)) return refused("registry_revision_unknown", "The server list has not been read yet. Wait for it, then confirm again.");
      const sent = await send(MARKETPLACE_OPS.install, request, installResult);
      if (sent.ok) return reconcile(request.draft.serverName, sent.value);
      // Nothing was written: read the list again, so the owner reviews the current one before confirming once more.
      if (sent.code === "revision_conflict") {
        try { await deps.reread(); return sent; }
        catch { return refused("conflict_list_unread", "The list changed, and it could not be read again.", { reconciled: "unread" }); }
      }
      // A write may have happened: find out from the registry, never by sending again.
      if (sent.lost || sent.code === "machine_outcome_unknown") return reconcile(request.draft.serverName);
      return sent;
    },
    reconcile,
  };
}
