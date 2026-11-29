import { describe, expect, it } from "vitest";
import { newMcpServer, type McpServer, type PortUpdate } from "@cortex/workspace-domain";
import { createMarketplacePort, registryToken, queryProblem, type InstallRequest, type MarketplaceDeps, type MarketplaceOp } from "../src/port/marketplace";
import { createRealPort } from "../src/port/real";
import { capabilitiesWire, scriptedTransport } from "./support";

/** The Marketplace seam of the real port: request shapes, answer checks, the local-only gate and install reconciliation. */
const REV = "a".repeat(64), PROOF = "b".repeat(64), TOKEN = `sha256:${"c".repeat(64)}`, NEXT = `sha256:${"d".repeat(64)}`;
const id = { name: "io.example/time", version: "2026.11.27" };
const pkg = { registryType: "pypi", identifier: "mcp-server-time", version: "2026.11.27" };
const preview = { planRevision: REV, package: pkg, entry: { command: "uvx", args: ["--no-config", "--isolated", "--no-python-downloads", "--default-index", "https://pypi.org/simple", "--from", "mcp-server-time==2026.11.27", "--", "mcp-server-time"], env: {} },
  environment: { EXAMPLE_TOKEN: { required: true, secret: true } }, arguments: [{ index: 0, name: "--example", required: false, format: "string", value: null }],
  missingInputs: { environment: ["EXAMPLE_TOKEN"], arguments: [] }, requiredExecutables: ["uvx", "python3"], cacheEnv: "UV_CACHE_DIR",
  isolationChoices: ["contained", "none"], noneRequiresConsent: true, requiresNone: false };
const draft = { id, packageIndex: 0, package: pkg, planRevision: REV, serverName: "time", isolation: "contained" as const, noneConfirmed: false, environment: { EXAMPLE_TOKEN: "example-not-a-secret" }, arguments: { "0": "value" } };
const request: InstallRequest = { expectedRevision: TOKEN, draft, probeId: PROOF, allowedTools: ["convert_time"], readOnlyTools: ["convert_time"], allowedToolsConfirmed: true, readOnlyToolsConfirmed: true };
/** A redacted env row as the settings read lists it: the name only, its value kept by the service. */
const row = (name: string) => ({ name, stored: true, action: "keep" as const, value: "" });
/** The entry the service stores for the PyPI draft: its uvx argv, the sent variable and the launcher's own cache variables. */
const installed = (patch: Partial<McpServer> = {}): McpServer => ({ ...newMcpServer(), name: "time", command: "/usr/bin/uvx",
  args: ["--no-config", "--isolated", "--no-python-downloads", "--default-index", "https://pypi.org/simple", "--from", "mcp-server-time==2026.11.27", "--", "mcp-server-time", "--example", "value"],
  env: [row("EXAMPLE_TOKEN"), row("UV_CACHE_DIR"), row("UV_LINK_MODE")], containment: "contained", allowedTools: ["convert_time"], readOnlyTools: ["convert_time"], ...patch });
const npmPkg = { registryType: "npm", identifier: "@example/time-mcp", version: "1.0.0" };
const npmRequest: InstallRequest = { ...request, draft: { ...draft, package: npmPkg, environment: {}, arguments: {} } };
/** The entry the service stores for the npm draft: its fixed launch prefix and separate cache variable. */
const npmInstalled = (patch: Partial<McpServer> = {}): McpServer => installed({ command: "/usr/bin/npx",
  args: ["--yes", "--prefix=/proc/self", "--userconfig=/dev/null", "--globalconfig=/proc/self/root/dev/null", "--registry=https://registry.npmjs.org", "--", "@example/time-mcp@1.0.0"],
  env: [row("npm_config_cache")], ...patch });

function deps(answer: (op: MarketplaceOp, params: unknown) => unknown, patch: Partial<MarketplaceDeps> = {}) {
  const sent: { op: MarketplaceOp; params: unknown }[] = [];
  let rereads = 0, servers: McpServer[] = [];
  const d: MarketplaceDeps = {
    call: async (op, params) => { sent.push({ op, params: structuredClone(params) }); return answer(op, params); },
    online: () => true, local: true,
    reread: async () => { rereads++; return { servers }; },
    ...patch,
  };
  return { port: createMarketplacePort(d), sent, rereads: () => rereads, setServers: (s: McpServer[]) => { servers = s; } };
}
const lost = () => { throw new Error("service_request_failed"); };

describe("MCP marketplace port", () => {
  it("searches with the query, an opaque cursor and a bounded limit, and checks the page", async () => {
    const t = deps(() => ({ ok: true, result: { cards: [{ id, title: "Time", description: "T." }, { id: { name: "io.example/x", version: "1" }, title: null, description: "X." }], nextCursor: "page-2" } }));
    expect(await t.port.search({ query: "  time ", limit: 500 })).toEqual({ ok: true, value: { cards: [{ id, title: "Time", description: "T." }, { id: { name: "io.example/x", version: "1" }, title: null, description: "X." }], nextCursor: "page-2" } });
    await t.port.search({ query: "time", cursor: "page-2" });
    await t.port.search({});
    expect(t.sent).toEqual([
      { op: "config.mcp.marketplace.search", params: { query: "time", limit: 100 } },
      { op: "config.mcp.marketplace.search", params: { query: "time", cursor: "page-2", limit: 30 } },
      { op: "config.mcp.marketplace.search", params: { limit: 30 } },
    ]);
  });

  it("refuses a query or cursor the contract refuses, before sending it", async () => {
    const t = deps(() => ({ ok: true, result: { cards: [], nextCursor: null } }));
    expect(queryProblem("ti")).toBe("Type at least 3 characters.");
    expect(queryProblem("ti\u0001me")).toBe("Remove control characters from the search.");
    expect(queryProblem("x".repeat(257))).toBe("The search is too long.");
    expect(queryProblem("")).toBeNull();
    expect(await t.port.search({ query: "ti" })).toMatchObject({ ok: false, code: "mcp_marketplace_invalid_request" });
    expect(await t.port.search({ query: " 🗓a " })).toMatchObject({ ok: false, code: "mcp_marketplace_invalid_request" });
    expect(await t.port.search({ query: "time", cursor: "x".repeat(2049) })).toMatchObject({ ok: false });
    expect(t.sent).toEqual([]);
  });

  it("reads a card for its exact id and keeps a plan row apart from a reason row", async () => {
    const t = deps(() => ({ ok: true, result: { id, title: "Time", description: "T.", unavailableReason: null, packages: [{ index: 0, plan: preview }, { index: 1, unavailableReason: "unsupported_registry" }] } }));
    const r = await t.port.card(id);
    expect(t.sent).toEqual([{ op: "config.mcp.marketplace.card", params: { id } }]);
    expect(r.ok && r.value.packages.map(p => p.plan ? "plan" : p.unavailableReason)).toEqual(["plan", "unsupported_registry"]);
    expect(r.ok && r.value.packages[0].plan?.isolationChoices).toEqual(["contained", "none"]);
  });

  it("keeps the repeated mark of a directory argument and a sandbox-only choice", async () => {
    const directory = { ...preview, environment: {}, missingInputs: { environment: [], arguments: [0] }, isolationChoices: ["contained"],
      arguments: [{ index: 0, name: null, required: true, format: "filepath", value: null, repeated: true }, { index: 1, name: "--flag", required: false, format: "string", value: null, repeated: "yes" }] };
    const r = await deps(() => ({ ok: true, result: { id, title: "Filesystem", description: "", unavailableReason: null, packages: [{ index: 0, plan: directory }] } })).port.card(id);
    const args = r.ok ? r.value.packages[0].plan?.arguments : undefined;
    expect(args?.[0]).toEqual({ index: 0, name: null, required: true, format: "filepath", value: null, repeated: true });
    // Only the literal `true` marks an argument repeated; any other value is not a mark.
    expect(args?.[1]).toEqual({ index: 1, name: "--flag", required: false, format: "string", value: null });
    expect(r.ok && r.value.packages[0].plan?.isolationChoices).toEqual(["contained"]);
  });

  it("keeps npm and PyPI previews and marks stale OCI variants unavailable", async () => {
    // Plan::argv/preview: preview args have no local cache path; OCI carries its pin in the identifier.
    const npm = { ...preview, package: npmPkg, entry: { command: "npx", env: {}, args: npmInstalled().args },
      requiredExecutables: ["npx", "node"], cacheEnv: "npm_config_cache" };
    const plans = [preview, npm, ...["docker.io/example/time:1.0.0", "docker.io/example/time@sha256:" + "e".repeat(64)].map(identifier => ({
      planRevision: REV, package: { registryType: "oci", identifier, version: null },
      entry: { command: "docker", args: ["run", "-i", "--rm", identifier], env: {} },
      environment: {}, arguments: [], missingInputs: { environment: [], arguments: [] }, requiredExecutables: ["docker"], cacheEnv: null,
      isolationChoices: ["none"], noneRequiresConsent: true, requiresNone: true,
    }))];
    const result = { id, title: "Time", description: "", unavailableReason: null,
      packages: [...plans.map((plan, index) => ({ index, plan })), { index: 4, unavailableReason: "invalid_package_pin" }] };
    expect(await deps(() => ({ ok: true, result })).port.card(id)).toEqual({ ok: true, value: { ...result,
      packages: [{ index: 0, plan: preview }, { index: 1, plan: npm }, { index: 2, unavailableReason: "unsupported_registry" },
        { index: 3, unavailableReason: "unsupported_registry" }, { index: 4, unavailableReason: "invalid_package_pin" }],
    } });
    for (const plan of [preview, npm]) {
      const malformed = { ...result, packages: [{ index: 0, plan: { ...plan, package: { ...plan.package, version: null } } }] };
      expect(await deps(() => ({ ok: true, result: malformed })).port.card(id)).toMatchObject({ ok: false, code: "invalid_response" });
    }
  });

  it.each([
    ["a card for another id", { id: { name: "io.example/other", version: "1" }, title: "O", description: "", unavailableReason: null, packages: [] }],
    ["a row with both a plan and a reason", { id, title: "T", description: "", unavailableReason: null, packages: [{ index: 0, plan: preview, unavailableReason: "x" }] }],
    ["a plan without its revision", { id, title: "T", description: "", unavailableReason: null, packages: [{ index: 0, plan: { ...preview, planRevision: "short" } }] }],
  ])("does not trust %s", async (_, result) => {
    const t = deps(() => ({ ok: true, result }));
    expect(await t.port.card(id)).toMatchObject({ ok: false, code: "invalid_response" });
  });

  it.each(["oci", "docker"])("refuses a stale %s draft without sending or rereading", async registryType => {
    const t = deps(() => { throw Error("Unexpected send"); });
    const stale = { ...draft, package: { registryType, identifier: "example/time:1.0.0", version: null } };
    expect(await t.port.probe(stale)).toMatchObject({ ok: false, code: "mcp_marketplace_plan_changed" });
    expect(await t.port.install({ ...request, draft: stale })).toMatchObject({ ok: false, code: "mcp_marketplace_plan_changed" });
    expect(t.sent).toEqual([]);
    expect(t.rereads()).toBe(0);
  });

  it("passes a service refusal through with its code and sanitized words", async () => {
    const t = deps(() => ({ ok: false, code: "mcp_marketplace_rate_limited", message: "Rate limited." }));
    expect(await t.port.search({ query: "time" })).toEqual({ ok: false, code: "mcp_marketplace_rate_limited", message: "Rate limited." });
  });

  it("sends the probe draft as it is, and checks the listed tools", async () => {
    const t = deps(() => ({ ok: true, result: { probeId: PROOF, expiresInSeconds: 600, tools: [{ name: "convert_time", hint: "read" }, { name: "reset", hint: "destructive" }, { name: "x", hint: null }] } }));
    const r = await t.port.probe(draft);
    expect(t.sent).toEqual([{ op: "config.mcp.marketplace.probe", params: { draft } }]);
    expect(r).toMatchObject({ ok: true, value: { probeId: PROOF, tools: [{ hint: "read" }, { hint: "destructive" }, { hint: null }] } });
    for (const tools of [[], [{ name: "a" }, { name: "a" }], [{ name: "a", hint: "maybe" }]]) {
      const bad = deps(() => ({ ok: true, result: { probeId: PROOF, expiresInSeconds: 600, tools } }));
      expect(await bad.port.probe(draft)).toMatchObject({ ok: false, code: "invalid_response" });
    }
  });

  it("a paired device sends neither probe nor install", async () => {
    const t = deps(() => ({ ok: true, result: {} }), { local: false });
    expect(await t.port.probe(draft)).toMatchObject({ ok: false, code: "remote_operation_refused" });
    expect(await t.port.install(request)).toMatchObject({ ok: false, code: "remote_operation_refused" });
    expect(t.sent).toEqual([]);
  });

  it("names the JSON-RPC remote refusal, and calls any other transport failure unanswered", async () => {
    const remote = deps(() => { throw new Error("remote_operation_refused"); });
    expect(await remote.port.probe(draft)).toMatchObject({ ok: false, code: "remote_operation_refused" });
    const gone = deps(lost);
    expect(await gone.port.probe(draft)).toMatchObject({ ok: false, code: "no_answer", lost: true });
    expect(gone.sent).toHaveLength(1);
  });

  it("installs the exact draft with the string registry token, then reads the list again", async () => {
    const t = deps(() => ({ ok: true, result: { name: "time", revision: NEXT, changed: true } }));
    expect(await t.port.install(request)).toEqual({ ok: true, value: { name: "time", revision: NEXT, changed: true } });
    expect(t.sent).toEqual([{ op: "config.mcp.marketplace.install", params: { ...request, expectedRevision: TOKEN } }]);
    expect(t.rereads()).toBe(1);
  });

  it.each([[undefined], [3], ["sha256:short"]])("refuses to install without a string registry token (%s)", async token => {
    const t = deps(() => ({ ok: true, result: {} }));
    expect(await t.port.install({ ...request, expectedRevision: token as string })).toMatchObject({ ok: false, code: "registry_revision_unknown" });
    expect(t.sent).toEqual([]);
  });

  it("after a stale registry it reads the list again and sends nothing more", async () => {
    const t = deps(() => ({ ok: false, code: "revision_conflict", message: "Configuration changed; reload it before saving." }));
    expect(await t.port.install({ ...request })).toMatchObject({ ok: false, code: "revision_conflict" });
    expect(t.sent).toHaveLength(1);
    expect(t.rereads()).toBe(1);
  });

  it.each([
    ["the entry it intended", [installed()], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["same pin but a different resolved argument", [installed({ args: [...installed().args.slice(0, -1), "other"] })], { ok: false, reconciled: "occupied" }],
    ["nothing under the name", [], { ok: false, code: "not_installed", reconciled: "absent" }],
    ["a different entry", [installed({ command: "/opt/other" })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["other grants", [installed({ allowedTools: ["convert_time", "reset"] })], { ok: false, reconciled: "occupied" }],
    ["the same launcher and grants but another package", [installed({ args: ["--from", "mcp-server-calendar==2.0.0"] })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["the same launcher and grants but no containment", [installed({ containment: "none" })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["the same launcher and grants but other variables", [installed({ env: [] })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["the same launcher and grants but without the launcher's cache variables", [installed({ env: [row("EXAMPLE_TOKEN")] })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["the same launcher and grants but one more variable", [installed({ env: [row("EXAMPLE_TOKEN"), row("UV_CACHE_DIR"), row("UV_LINK_MODE"), row("EXTRA")] })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["the same launcher and grants but a version that only contains the pin", [installed({ args: ["--from", "mcp-server-time==12026.11.270"] })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
  ])("a lost install reply is settled from the registry: %s", async (_, servers, outcome) => {
    for (const answer of [lost, () => ({ ok: false, code: "machine_outcome_unknown", message: "Unknown." })]) {
      const t = deps(answer);
      t.setServers(servers);
      expect(await t.port.install(request)).toMatchObject(outcome);
      expect(t.sent).toHaveLength(1);
      expect(t.rereads()).toBe(1);
    }
  });

  it.each([
    ["the entry it intended", [npmInstalled()], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["no cache variable", [npmInstalled({ env: [] })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["the PyPI cache variables", [npmInstalled({ env: [row("UV_CACHE_DIR"), row("UV_LINK_MODE")] })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
    ["a longer version that contains the pin", [npmInstalled({ args: ["--yes", "--", "@example/time-mcp@11.0.0"] })], { ok: false, code: "entry_unconfirmed", reconciled: "occupied" }],
  ])("a lost npm install reply is settled from the registry: %s", async (_, servers, outcome) => {
    const t = deps(lost);
    t.setServers(servers);
    expect(await t.port.install(npmRequest)).toMatchObject(outcome);
    expect(t.sent).toHaveLength(1);
    expect(t.rereads()).toBe(1);
  });

  it("a later read cannot confirm an unknown write, even with visibly identical settings", async () => {
    const t = deps(() => ({ ok: true, result: {} }));
    t.setServers([installed()]);
    expect(await t.port.reconcile("time")).toMatchObject({ ok: false, reconciled: "occupied" });
    expect(t.sent).toEqual([]);
  });

  it("a saved install whose list cannot be read again is not reported as refreshed", async () => {
    const t = deps(() => ({ ok: true, result: { name: "time", revision: NEXT, changed: true } }), { reread: () => Promise.reject(new Error("down")) });
    expect(await t.port.install(request)).toMatchObject({ ok: false, code: "saved_list_unread", reconciled: "unread" });
    expect(t.sent).toHaveLength(1);
  });

  it("a confirmed write stays confirmed across failed refreshes", async () => {
    const saved = { name: "time", revision: NEXT, changed: true };
    let unread = true;
    const t = deps(() => ({ ok: true, result: saved }), { reread: async () => { if (unread) throw Error(); return { token: TOKEN, servers: [] }; } });
    const r = await t.port.install(request);
    expect(r).toMatchObject({ ok: false, code: "saved_list_unread", saved });
    unread = false;
    expect(await t.port.reconcile("time", r.ok ? undefined : r.saved)).toEqual({ ok: true, value: saved });
    expect(t.sent).toHaveLength(1);
  });

  it("a stale registry whose list cannot be read again is reported as unread, not as read", async () => {
    const t = deps(() => ({ ok: false, code: "revision_conflict", message: "Stale." }), { reread: () => Promise.reject(new Error("down")) });
    expect(await t.port.install(request)).toMatchObject({ ok: false, code: "conflict_list_unread", reconciled: "unread" });
    expect(t.sent).toHaveLength(1);
  });

  it("keeps catalog variables named like object properties as own entries", async () => {
    const raw = JSON.parse('{"__proto__":{"required":true,"secret":false},"constructor":{"required":false,"secret":true}}');
    const t = deps(() => ({ ok: true, result: { id, title: "Time", description: "T.", unavailableReason: null, packages: [{ index: 0, plan: { ...preview, environment: raw } }] } }));
    const r = await t.port.card(id);
    const env = r.ok ? r.value.packages[0].plan!.environment : {};
    expect(Object.keys(env).sort()).toEqual(["__proto__", "constructor"]);
    expect(Object.getPrototypeOf(env)).toBe(Object.prototype);
  });

  it("an unreadable registry after a lost reply is reported, not retried", async () => {
    const t = deps(lost, { reread: () => Promise.reject(new Error("down")) });
    expect(await t.port.install(request)).toMatchObject({ ok: false, code: "outcome_unknown", reconciled: "unread" });
    expect(t.sent).toHaveLength(1);
  });
});

describe("MCP marketplace in the real port", () => {
  const service = () => {
    const s = scriptedTransport({
      "service.capabilities": () => ({ methods: ["machine.call"], machine: true }),
      "projects.list": () => [],
      "capabilities.get": () => capabilitiesWire(["capabilities.get", "project.snapshot"]),
    });
    let token = TOKEN, servers: McpServer[] = [];
    s.answers["machine.call"] = message => {
      const call = message as { op: string; params?: unknown };
      if (call.op === "config.read") return { ok: true, result: { machineName: "Desk", config: { active: null, unavailable: null, projects: {}, revisions: { mcp_servers: parseInt(token.slice(7, 19), 16) }, surfaces: { mcp_servers: servers } }, connections: [], tokens: { mcp_servers: token } } };
      if (call.op === "config.mcp.marketplace.install") { servers = [installed()]; token = NEXT; return { ok: true, result: { name: "time", revision: NEXT, changed: true } }; }
      return { ok: false, code: "unexpected", message: call.op };
    };
    return s;
  };
  const machineCalls = (s: ReturnType<typeof service>) => s.calls.filter(c => c.operation === "machine.call").map(c => c.message as { op: string; params?: Record<string, unknown> });

  it("on the desktop installs with the token of the last settings read and shows the new list", async () => {
    const s = service();
    const p = createRealPort({ transport: s.transport, actorId: "local-peer", registry: true, localCode: true });
    const updates: PortUpdate[] = [];
    p.subscribe(u => updates.push(u));
    await p.query("capabilities.get", {});
    await p.query("machine.facts", {});
    expect(p.marketplace!.local).toBe(true);
    expect(await p.marketplace!.install(request)).toMatchObject({ ok: true, value: { name: "time" } });
    const install = machineCalls(s).find(c => c.op === "config.mcp.marketplace.install")!;
    expect(install.params).toEqual({ ...request, expectedRevision: TOKEN });
    // The list is read again and handed to the screen with the installed entry.
    const shown = updates.flatMap(u => u.kind === "machine" ? [u.facts.patch.config?.surfaces?.mcp_servers] : []).at(-1);
    expect(shown?.map(x => x.name)).toEqual(["time"]);
  });

  it("does not mistake a missing registry surface for a read of an empty list", async () => {
    const s = service();
    const p = createRealPort({ transport: s.transport, actorId: "local-peer", registry: true, localCode: true });
    await p.query("capabilities.get", {});
    await p.query("machine.facts", {});
    s.answers["machine.call"] = message => (message as { op: string }).op === "config.read"
      ? { ok: true, result: { config: { projects: {}, revisions: {}, surfaces: {} }, connections: [], tokens: { mcp_servers: TOKEN } } }
      : { ok: false, code: "machine_outcome_unknown", message: "Unknown." };
    expect(await p.marketplace!.install(request)).toMatchObject({ ok: false, reconciled: "unread" });
    expect(machineCalls(s).filter(c => c.op.endsWith(".install"))).toHaveLength(1);
  });

  const settings = (token: string, servers: McpServer[] = [], unavailable: string | null = null) => ({
    ok: true, result: { config: { projects: {}, active: null, unavailable, surfaces: { mcp_servers: servers },
      revisions: { mcp_servers: token === "absent" ? 0 : parseInt(token.slice(7, 19), 16) } }, tokens: { mcp_servers: token }, connections: [] },
  });

  it.each([true, false])("uses the full hash and rows despite an aggregate error (write confirmed: %s)", async confirmed => {
    const s = service();
    const p = createRealPort({ transport: s.transport, actorId: "local-peer", registry: true, localCode: true });
    const saved = { name: "time", revision: NEXT, changed: true };
    // config_read_model/settings.rs assembles the independently read MCP surface
    // alongside the first error message from any settings surface.
    const unrelated = "defaults.json is invalid; repair it by hand.";
    let current = settings(TOKEN, [installed({ name: "other" })], unrelated);
    s.answers["machine.call"] = message => {
      const { op } = message as { op: string };
      if (op === "config.read") return current;
      current = settings(NEXT, [installed({ name: "other" }), installed()], unrelated);
      return confirmed ? { ok: true, result: saved } : { ok: false, code: "machine_outcome_unknown" };
    };
    const updates: PortUpdate[] = [];
    const stop = p.subscribe(u => updates.push(u));
    try {
      await p.query("capabilities.get", {});
      const [before] = await p.query("machine.facts", {});
      expect(before.patch.config?.surfaces.mcp_servers.map(s => s.name)).toEqual(["other"]);
      expect(registryToken(before.patch.config)).toBe(TOKEN);
      expect(await p.marketplace!.install({ ...request, expectedRevision: registryToken(before.patch.config) })).toMatchObject(
        confirmed ? { ok: true, value: saved } : { ok: false, code: "entry_unconfirmed", reconciled: "occupied" });
      const last = updates.flatMap(u => u.kind === "machine" && u.facts.patch.config ? [u.facts.patch.config] : []).at(-1);
      expect(registryToken(last)).toBe(NEXT);
      expect(last?.surfaces.mcp_servers.map(s => s.name)).toEqual(["other", "time"]);
      expect(machineCalls(s).filter(c => c.op.endsWith(".install")).map(c => c.params?.expectedRevision)).toEqual([TOKEN]);
    } finally { stop(); }
  });

  it.each([true, false])("keeps the unavailable fallback distinct from genuine absence (write confirmed: %s)", async confirmed => {
    const s = service();
    const p = createRealPort({ transport: s.transport, actorId: "local-peer", registry: true, localCode: true });
    await p.query("capabilities.get", {});
    const [before] = await p.query("machine.facts", {});
    const saved = { name: "time", revision: NEXT, changed: true };
    let unavailable: string | null = "mcp-servers.json is not valid UTF-8 JSON; repair it by hand. Nothing was changed.";
    s.answers["machine.call"] = message => (message as { op: string }).op === "config.read"
      ? settings("absent", [], unavailable)
      : confirmed ? { ok: true, result: saved } : { ok: false, code: "machine_outcome_unknown" };
    const result = await p.marketplace!.install({ ...request, expectedRevision: registryToken(before.patch.config) });
    expect(result).toMatchObject({ ok: false, reconciled: "unread", ...(confirmed ? { code: "saved_list_unread", saved } : { code: "outcome_unknown" }) });
    unavailable = "defaults.json is invalid; repair it by hand.";
    expect(await p.marketplace!.reconcile("time", result.ok ? undefined : result.saved)).toMatchObject({ ok: false, reconciled: "unread" });
    unavailable = null;
    expect(await p.marketplace!.reconcile("time", result.ok ? undefined : result.saved)).toMatchObject(
      confirmed ? { ok: true, value: saved } : { ok: false, reconciled: "absent" });
    expect(machineCalls(s).filter(c => c.op.endsWith(".install"))).toHaveLength(1);
  });

  it("cannot establish absence from contradictory list and token revisions", async () => {
    const s = service();
    const p = createRealPort({ transport: s.transport, actorId: "local-peer", registry: true, localCode: true });
    await p.query("capabilities.get", {});
    const ambiguous = settings("absent");
    ambiguous.result.config.revisions.mcp_servers = 1;
    s.answers["machine.call"] = () => ambiguous;
    expect(await p.marketplace!.reconcile("time")).toMatchObject({ code: "outcome_unknown", reconciled: "unread" });
    expect(machineCalls(s).filter(c => c.op.endsWith(".install"))).toEqual([]);
  });

  it("holds confirmation to the shown list and fences a delayed older facts response", async () => {
    const s = service();
    s.answers["projects.list"] = () => [{ projectId: "p", canonicalRoot: "/example", displayName: "Example", activation: {} }];
    const project = { ok: true, result: { value: { revisions: {} }, tokens: {} } };
    let entered!: () => void, release!: () => void;
    const waiting = new Promise<void>(resolve => { entered = resolve; });
    const gate = new Promise<void>(resolve => { release = resolve; });
    let hold = false, current = settings(TOKEN);
    // Same short numeric revision, different full token.
    const external = TOKEN.slice(0, -1) + "e";
    const other = installed({ name: "other" });
    s.answers["machine.call"] = async message => {
      const { op, params } = message as { op: string; params: { expectedRevision: string } };
      if (op === "config.read") return current;
      if (op === "project.config.read") {
        if (hold) { hold = false; entered(); await gate; }
        return project;
      }
      if (params.expectedRevision !== current.result.tokens.mcp_servers) return { ok: false, code: "revision_conflict" };
      current = settings(NEXT, [other, installed()]);
      return { ok: true, result: { name: "time", revision: NEXT, changed: true } };
    };
    const p = createRealPort({ transport: s.transport, actorId: "local-peer", registry: true, localCode: true });
    await p.query("capabilities.get", {});
    const [shown] = await p.query("machine.facts", {});
    const updates: PortUpdate[] = [];
    const stop = p.subscribe(u => updates.push(u));
    try {
      current = settings(external, [other]); hold = true;
      const earlier = p.query("machine.facts", {});
      await waiting;
      expect(await p.marketplace!.install({ ...request, expectedRevision: registryToken(shown.patch.config) })).toMatchObject({ code: "revision_conflict" });
      const shownToken = () => updates.flatMap(u => u.kind === "machine" && u.facts.patch.config ? [registryToken(u.facts.patch.config)] : []).at(-1);
      expect(shownToken()).toBe(external);
      expect(await p.marketplace!.install({ ...request, expectedRevision: shownToken()! })).toMatchObject({ ok: true });
      expect(shownToken()).toBe(NEXT);
      release();
      const [delayed] = await earlier;
      expect(delayed.patch.config?.surfaces.mcp_servers.map(s => s.name)).toEqual(["other", "time"]);
      expect(registryToken(delayed.patch.config)).toBe(NEXT);
      expect(machineCalls(s).filter(c => c.op.endsWith(".install")).map(c => c.params?.expectedRevision)).toEqual([TOKEN, external]);
    } finally { release(); stop(); }
  });

  it("without the local desktop peer sends no probe or install over the transport", async () => {
    const s = service();
    const p = createRealPort({ transport: s.transport, actorId: "phone", registry: true });
    await p.query("capabilities.get", {});
    await p.query("machine.facts", {});
    expect(await p.marketplace!.probe(draft)).toMatchObject({ ok: false, code: "remote_operation_refused" });
    expect(await p.marketplace!.install(request)).toMatchObject({ ok: false, code: "remote_operation_refused" });
    expect(machineCalls(s).filter(c => c.op.startsWith("config.mcp.marketplace."))).toEqual([]);
  });
});
