import { render } from "solid-js/web";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { emptyWorkspace, LOCAL_MACHINE_ID, newMcpServer, type WorkspaceState } from "@cortex/workspace-domain";
import { Workspace } from "../src";
import type { Answer, CatalogCard, CatalogId, CatalogPlan, InstallRequest, InstallResult, MarketplacePort, ProbeDraft, ProbeResult, SearchPage } from "../src/port/marketplace";
import { createRealPort } from "../src/port/real";
import { capabilitiesWire, scriptedTransport, flush, projection, scriptedPort } from "./support";

/**
 * The MCP catalog tab and its install wizard, driven through the Settings screen with a scripted marketplace port: search
 * and its pages, refusal reasons, the probe, the owner's own grants and the install, with every failure leaving nothing.
 */
let dispose: (() => void) | undefined;
beforeEach(() => { localStorage.clear(); sessionStorage.clear(); });
afterEach(() => { dispose?.(); dispose = undefined; document.body.innerHTML = ""; });

const settled = async () => { for (let i = 0; i < 12; i++) await flush(); };
const all = <T extends Element = HTMLElement>(selector: string) => [...document.querySelectorAll<T>(selector)];
const button = (text: string) => all<HTMLElement>("button, a").find(b => b.textContent?.trim() === text || b.getAttribute("aria-label") === text);
const input = (label: string) => document.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)!;
const type = async (label: string, value: string) => { const el = input(label); el.value = value; el.dispatchEvent(new Event("input", { bubbles: true })); await settled(); };
const tick = async (label: string) => { input(label).click(); await settled(); };
const press = async (text: string) => { button(text)!.click(); await settled(); };
const why = (text: string) => button(text)?.getAttribute("data-why");
const text = () => document.body.textContent ?? "";
const CATALOG = `/settings/machine/${LOCAL_MACHINE_ID}/orchestration/tools?tab=catalog`;

const REV = "a".repeat(64), PROOF = "b".repeat(64);
const TIME: CatalogId = { name: "io.example/time", version: "2026.11.27" };
const plan = (patch: Partial<CatalogPlan> = {}): CatalogPlan => ({
  planRevision: REV, package: { registryType: "pypi", identifier: "mcp-server-time", version: "2026.11.27" },
  entry: { command: "uvx", args: ["--no-config", "--from", "mcp-server-time==2026.11.27", "--", "mcp-server-time"], env: {} },
  environment: { EXAMPLE_TOKEN: { required: true, secret: true } },
  arguments: [{ index: 0, name: "--example", required: false, format: "string", value: null }],
  missingInputs: { environment: ["EXAMPLE_TOKEN"], arguments: [] }, requiredExecutables: ["uvx", "python3"], cacheEnv: "UV_CACHE_DIR",
  isolationChoices: ["contained", "none"], noneRequiresConsent: true, requiresNone: false, ...patch,
});
const timeCard = (p = plan()): CatalogCard => ({ id: TIME, title: "Time", description: "Time and timezone conversion.", unavailableReason: null, packages: [{ index: 0, plan: p }] });
const probed: ProbeResult = { probeId: PROOF, expiresInSeconds: 600, tools: [{ name: "convert_time", hint: "read" }, { name: "reset", hint: "destructive" }, { name: "plain", hint: null }] };

type Deferred<T> = { resolve: (v: T) => void; promise: Promise<T> };
const deferred = <T,>(): Deferred<T> => { let resolve!: (v: T) => void; const promise = new Promise<T>(r => { resolve = r; }); return { resolve, promise }; };
/** A marketplace whose every call is recorded and answered by the test, now or later. */
function market(local = true) {
  const calls = { search: [] as Parameters<MarketplacePort["search"]>[0][], card: [] as CatalogId[], probe: [] as ProbeDraft[], install: [] as InstallRequest[], reconcile: [] as string[] };
  const answers = {
    search: (_: Parameters<MarketplacePort["search"]>[0]): Answer<SearchPage> | Promise<Answer<SearchPage>> => ({ ok: true, value: { cards: [], nextCursor: null } }),
    card: (_: CatalogId): Answer<CatalogCard> | Promise<Answer<CatalogCard>> => ({ ok: true, value: timeCard() }),
    probe: (_: ProbeDraft): Answer<ProbeResult> | Promise<Answer<ProbeResult>> => ({ ok: true, value: probed }),
    install: (r: InstallRequest): Answer<InstallResult> | Promise<Answer<InstallResult>> => ({ ok: true, value: { name: r.draft.serverName, revision: `sha256:${"d".repeat(64)}`, changed: true } }),
    reconcile: (_: string, _saved?: InstallResult): Answer<InstallResult> | Promise<Answer<InstallResult>> => ({ ok: false, code: "not_installed", message: "", reconciled: "absent" }),
  };
  const port: MarketplacePort = {
    local,
    async search(p) { calls.search.push(p); return answers.search(p); },
    async card(id) { calls.card.push(id); return answers.card(id); },
    async probe(d) { calls.probe.push(structuredClone(d)); return answers.probe(d); },
    async install(r) { calls.install.push(structuredClone(r)); return answers.install(r); },
    async reconcile(name, saved) { calls.reconcile.push(name); return answers.reconcile(name, saved); },
  };
  return { port, calls, answers };
}
function world(patch?: (s: WorkspaceState) => void): WorkspaceState {
  const state = emptyWorkspace();
  state.machines[0].connection = "connected";
  state.machines[0].config.surfaces.mcp_servers = [{ ...newMcpServer(), name: "docs", command: "/opt/docs", enabled: true, allowedTools: ["read"], readOnlyTools: ["read"] }];
  state.machines[0].config.revisions.mcp_servers = 3;
  Object.assign(state.machines[0].config, { mcpRegistryToken: `sha256:${REV}` });
  patch?.(state);
  return state;
}
async function open(mk = market(), state = world(), path = CATALOG) {
  const s = scriptedPort({ capabilities: { everything: true, operations: [] } });
  Object.assign(s.port, { marketplace: mk.port });
  history.replaceState(null, "", path);
  const root = document.createElement("div");
  document.body.append(root);
  dispose = render(() => <Workspace port={s.port} />, root);
  await settled();
  s.emit(projection("1", state));
  await settled();
  return { s, mk };
}
const search = async (query: string) => { await type("Search the catalog", query); await press("Search"); };
/** Opens the time card and its wizard, with the required secret typed. */
async function wizard(mk = market(), state = world()) {
  const opened = await open(mk, state);
  mk.answers.search = () => ({ ok: true, value: { cards: [{ id: TIME, title: "Time", description: "Time and timezone conversion." }], nextCursor: null } });
  await search("time");
  await press("Open Time");
  await press("Install package 1");
  return opened;
}

describe("MCP catalog", () => {
  it("is a tab beside the server list, and the server list keeps its own tab", async () => {
    await open(market(), world(), `/settings/machine/${LOCAL_MACHINE_ID}/orchestration/tools`);
    expect(all('[role="tab"]').map(t => t.textContent)).toEqual(expect.arrayContaining(["Servers", "Catalog"]));
    expect(text()).toContain("docs");
    expect(input("Search the catalog")).toBeNull();
  });

  it("searches by name, pages with the same query and its opaque cursor, and keeps earlier cards", async () => {
    const { mk } = await open();
    mk.answers.search = p => ({ ok: true, value: p.cursor
      ? { cards: [{ id: { name: "io.example/time-b", version: "1" }, title: "Time B", description: "Second page." }], nextCursor: null }
      : { cards: [{ id: TIME, title: "Time", description: "Time and timezone conversion." }], nextCursor: "page-2" } });
    await search(" 🗓ab ");
    expect(mk.calls.search).toEqual([{ query: "🗓ab", limit: 30 }]);
    expect(text()).toContain("Time and timezone conversion.");
    // Editing the field does not change what the next page repeats.
    await type("Search the catalog", "something else");
    await press("Show more");
    expect(mk.calls.search[1]).toEqual({ query: "🗓ab", cursor: "page-2", limit: 30 });
    expect(text()).toContain("Time and timezone conversion.");
    expect(text()).toContain("Second page.");
    expect(button("Show more")).toBeUndefined();
  });

  it("asks for three characters before searching, and an empty field lists the latest servers", async () => {
    const { mk } = await open();
    await search("ti");
    await search(" 🗓a ");
    expect(mk.calls.search).toEqual([]);
    expect(text()).toContain("Type at least 3 characters.");
    await search("");
    expect(mk.calls.search).toEqual([{ limit: 30 }]);
    expect(text()).toContain("No servers match this search.");
  });

  it("drops the answer of a search that a newer one replaced", async () => {
    const { mk } = await open();
    const slow = deferred<Answer<SearchPage>>();
    mk.answers.search = p => p.query === "slow" ? slow.promise : { ok: true, value: { cards: [{ id: TIME, title: "Fresh", description: "Newest." }], nextCursor: null } };
    await search("slow");
    expect(text()).toContain("Searching the catalog…");
    await search("fresh");
    slow.resolve({ ok: true, value: { cards: [{ id: { name: "io.example/old", version: "1" }, title: "Stale", description: "Old." }], nextCursor: null } });
    await settled();
    expect(text()).toContain("Newest.");
    expect(text()).not.toContain("Stale");
  });

  it("drops the answer of a card the owner left before it arrived", async () => {
    const { mk } = await open();
    mk.answers.search = () => ({ ok: true, value: { cards: [{ id: TIME, title: "Time", description: "T." }, { id: { name: "io.example/other", version: "1" }, title: "Other", description: "O." }], nextCursor: null } });
    await search("time");
    const slow = deferred<Answer<CatalogCard>>();
    mk.answers.card = id => id.name === TIME.name ? slow.promise : { ok: true, value: { id, title: "Other", description: "Other card.", unavailableReason: "remote_only", packages: [] } };
    await press("Open Time");
    await press("Back to results");
    await press("Open Other");
    slow.resolve({ ok: true, value: timeCard() });
    await settled();
    expect(text()).toContain("Other card.");
    expect(button("Install package 1")).toBeUndefined();
  });

  it("says why a card or one of its packages cannot be installed", async () => {
    const { mk } = await open();
    mk.answers.search = () => ({ ok: true, value: { cards: [{ id: { name: "io.example/remote-time", version: "1.0.0" }, title: "Remote Time", description: "HTTP only." }, { id: { name: "io.example/too-many-inputs", version: "1.0.0" }, title: "Too Many Inputs", description: "Rows." }], nextCursor: null } });
    mk.answers.card = id => ({ ok: true, value: id.name.endsWith("remote-time")
      ? { id, title: "Remote Time", description: "HTTP only.", unavailableReason: "remote_only", packages: [] }
      : { id, title: "Too Many Inputs", description: "Rows.", unavailableReason: "no_supported_package", packages: [{ index: 0, unavailableReason: "unsupported_environment" }] } });
    await search("time");
    await press("Open Remote Time");
    expect(document.querySelector("[data-card-reason]")?.getAttribute("data-card-reason")).toBe("remote_only");
    expect(text()).toContain("only as a remote (HTTP) server");
    await press("Back to results");
    await press("Open Too Many Inputs");
    expect(text()).toContain("None of its packages can be installed here.");
    expect(text()).toContain("Its environment variables are unsupported, repeated or too many.");
    expect(document.querySelector("[data-row-reason]")?.getAttribute("data-row-reason")).toBe("unsupported_environment");
    expect(button("Install package 1")).toBeUndefined();
  });

  it("shows a search or card refusal in words, and retries only when asked", async () => {
    const { mk } = await open();
    mk.answers.search = () => ({ ok: false, code: "mcp_marketplace_rate_limited", message: "Too many." });
    await search("time");
    expect(text()).toContain("The catalog is limiting requests.");
    expect(mk.calls.search).toHaveLength(1);
    mk.answers.search = () => ({ ok: true, value: { cards: [{ id: TIME, title: "Time", description: "T." }], nextCursor: null } });
    await press("Search");
    mk.answers.card = () => ({ ok: false, code: "mcp_marketplace_not_found", message: "Gone." });
    await press("Open Time");
    expect(text()).toContain("The catalog no longer has this server version.");
    expect(mk.calls.card).toHaveLength(1);
    mk.answers.card = () => ({ ok: true, value: timeCard() });
    await press("Read again");
    expect(mk.calls.card).toHaveLength(2);
    expect(button("Install package 1")).toBeTruthy();
  });

  it("probes, takes only the owner's grants with two confirmations, installs once and lists the server", async () => {
    const { mk, s } = await wizard();
    // The secret is a hidden input, and nothing can be probed before it is entered.
    expect(input("Value of EXAMPLE_TOKEN").type).toBe("password");
    expect(why("Probe")).toBe("Enter EXAMPLE_TOKEN.");
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await type("Argument --example", "value");
    expect(why("Probe")).toBeNull();
    await press("Probe");
    expect(mk.calls.probe).toEqual([{ id: TIME, packageIndex: 0, package: plan().package, planRevision: REV, serverName: "time", isolation: "contained", noneConfirmed: false, environment: { EXAMPLE_TOKEN: "example-not-a-secret" }, arguments: { "0": "value" } }]);
    // Hints are shown, never ticked.
    expect(all("[data-hint]").map(h => h.textContent)).toEqual(["Server says: read-only", "Server says: destructive", "No hint from the server"]);
    expect(all<HTMLInputElement>("[data-grants] input[type=checkbox]").every(c => !c.checked)).toBe(true);
    expect(input("convert_time read-only").disabled).toBe(true);
    expect(why("Install")).toBe("Allow at least one tool first");
    await tick("Allow plain");
    await tick("Allow convert_time");
    await tick("convert_time read-only");
    expect(why("Install")).toBe("Confirm the allowed tools first");
    await tick("Confirm the allowed tools");
    expect(why("Install")).toBe("Confirm the read-only tools first");
    // A change of the grants takes a confirmation back.
    await tick("Allow reset"); await tick("Allow reset");
    expect(input("Confirm the allowed tools").checked).toBe(false);
    await tick("Confirm the allowed tools");
    await tick("Confirm the read-only tools");
    expect(mk.calls.install).toHaveLength(0);
    await press("Install");
    expect(mk.calls.install).toEqual([{ expectedRevision: `sha256:${REV}`, draft: mk.calls.probe[0], probeId: PROOF, allowedTools: ["convert_time", "plain"], readOnlyTools: ["convert_time"], allowedToolsConfirmed: true, readOnlyToolsConfirmed: true }]);
    // The ordinary server list, where the machine's next read shows the new entry like any other.
    expect(location.pathname).toBe(`/settings/machine/${LOCAL_MACHINE_ID}/orchestration/tools`);
    expect(location.search).toBe("");
    s.emit(projection("2", world(w => { w.machines[0].config.surfaces.mcp_servers.push({ ...newMcpServer(), name: "time", command: "/usr/bin/uvx", enabled: true, allowedTools: ["convert_time", "plain"], readOnlyTools: ["convert_time"] }); })));
    await settled();
    expect(button("Edit time")).toBeTruthy();
    expect(text()).toContain("2 tools for writing workers, 1 for read-only roles");
    // Nothing the owner typed was kept anywhere.
    expect(JSON.stringify({ ...localStorage })).not.toContain("example-not-a-secret");
    expect(JSON.stringify({ ...sessionStorage })).not.toContain("example-not-a-secret");
  });

  it.each([[true, "paste"], [false, "paste"], [true, "drop"]] as const)("preserves exact multiline environment input through probe and install (hidden: %s, event: %s)", async (secret, action) => {
    const mk = market();
    mk.answers.card = () => ({ ok: true, value: timeCard(plan({ environment: { EXAMPLE_TOKEN: { secret, required: true } } })) });
    await wizard(mk);
    const value = "  synthetic-first\r\nsynthetic-middle\nsynthetic-end\n";
    await type("Value of EXAMPLE_TOKEN", "old-single-line");
    const field = input("Value of EXAMPLE_TOKEN");
    expect(field.type).toBe(secret ? "password" : "text");
    const transfer = () => {
      const event = new Event(action, { bubbles: true, cancelable: true });
      Object.defineProperty(event, action === "paste" ? "clipboardData" : "dataTransfer",
        { value: { getData: (format: string) => format === "text/plain" ? value : "" } });
      input("Value of EXAMPLE_TOKEN").dispatchEvent(event);
      return event.defaultPrevented;
    };
    // The full transfer replaces the prior value before the single-line control can strip its breaks.
    expect(transfer()).toBe(true);
    await settled();
    expect(document.body.innerHTML).not.toContain("synthetic-");
    expect(field.value).not.toContain("synthetic-");
    expect(input("Value of EXAMPLE_TOKEN")).toBeNull();
    expect(why("Probe")).toBeNull();
    await press("Probe");
    expect(mk.calls.probe[0].environment).toEqual({ EXAMPLE_TOKEN: value });
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Clear EXAMPLE_TOKEN");
    expect(why("Probe")).toBe("Enter EXAMPLE_TOKEN.");
    expect(document.querySelector("[data-grants]")).toBeNull();
    expect(input("Value of EXAMPLE_TOKEN").value).toBe("");
    expect(transfer()).toBe(true);
    await settled();
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Install");
    expect(mk.calls.install.map(r => r.draft.environment)).toEqual([{ EXAMPLE_TOKEN: value }]);
    expect(document.body.innerHTML).not.toContain("synthetic-");
    expect(JSON.stringify({ ...localStorage, ...sessionStorage })).not.toContain("synthetic-");
  });

  it("an edit after the probe drops it and every grant chosen from it", async () => {
    const { mk } = await wizard();
    await type("Value of EXAMPLE_TOKEN", "first-value");
    await press("Probe");
    await tick("Allow plain");
    await type("Value of EXAMPLE_TOKEN", "second-value");
    expect(document.querySelector("[data-grants]")).toBeNull();
    expect(why("Install")).toBe("Probe the server first");
    await press("Probe");
    expect(mk.calls.probe.map(d => d.environment.EXAMPLE_TOKEN)).toEqual(["first-value", "second-value"]);
    expect(input("Allow plain").checked).toBe(false);
  });

  it.each([
    ["mcp_marketplace_executable_missing", "uvx is not on the tool path.", "Install what is missing (uvx, python3)"],
    ["mcp_marketplace_probe_timeout", "Timed out.", "did not list its tools within the time limit"],
    ["mcp_marketplace_probe_empty", "Empty.", "listed no tools"],
    ["mcp_marketplace_probe_cleanup_unconfirmed", "Container cortex-probe-1 may remain.", "Container cortex-probe-1 may remain."],
  ])("a probe that fails with %s says so and saves nothing", async (code, message, shown) => {
    const { mk, s } = await wizard();
    mk.answers.probe = () => ({ ok: false, code, message });
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    expect(document.querySelector("[data-probe-error]")?.getAttribute("data-probe-error")).toBe(code);
    expect(text()).toContain(shown);
    expect(document.querySelector("[data-grants]")).toBeNull();
    expect(why("Install")).toBe("Probe the server first");
    await press("Install");
    expect(mk.calls.install).toEqual([]);
    expect(s.commands).toEqual([]);
    expect(mk.calls.probe).toHaveLength(1);
  });

  it("shows progress while probing, and a probe the owner stopped waiting for is ignored", async () => {
    const { mk } = await wizard();
    const slow = deferred<Answer<ProbeResult>>();
    mk.answers.probe = () => slow.promise;
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    expect(text()).toContain("Starting the server and listing its tools…");
    expect(input("Value of EXAMPLE_TOKEN").disabled).toBe(true);
    await press("Stop waiting");
    slow.resolve({ ok: true, value: probed });
    await settled();
    expect(document.querySelector("[data-grants]")).toBeNull();
    expect(text()).toContain("nothing was installed");
  });

  it.each(["docker.io/example/time:1.0.0", `docker.io/example/time@sha256:${"e".repeat(64)}`])("requires explicit Docker consent through the real port: %s", async identifier => {
    const docker = plan({ package: { registryType: "oci", identifier, version: null }, entry: { command: "docker", args: ["run", "-i", "--rm", identifier], env: {} },
      environment: {}, arguments: [], missingInputs: { environment: [], arguments: [] }, requiredExecutables: ["docker"], cacheEnv: null, isolationChoices: ["none"], requiresNone: true });
    const mk = market();
    const transport = scriptedTransport({
      "service.capabilities": () => ({ methods: ["machine.call"], machine: true }),
      "projects.list": () => [],
      "capabilities.get": () => capabilitiesWire(["capabilities.get", "project.snapshot"]),
      "machine.call": message => {
        const { op } = message as { op: string };
        if (op === "config.read") return { ok: true, result: { machineName: "Desk", config: { active: null, unavailable: null, projects: {}, revisions: { mcp_servers: 0 }, surfaces: { mcp_servers: [] } }, connections: [], tokens: { mcp_servers: "absent" } } };
        if (op.endsWith(".card")) return { ok: true, result: timeCard(docker) };
        if (op.endsWith(".probe")) return { ok: true, result: probed };
        if (op.endsWith(".install")) return { ok: true, result: { name: "time", revision: `sha256:${"c".repeat(64)}`, changed: true } };
        throw Error("Unexpected operation");
      },
    });
    const real = createRealPort({ transport: transport.transport, actorId: "local-peer", registry: true, localCode: true });
    await real.query("capabilities.get", {});
    const [observed] = await real.query("machine.facts", {});
    Object.assign(mk.port, { card: real.marketplace!.card, probe: real.marketplace!.probe, install: real.marketplace!.install });
    const calls = (suffix: string) => transport.calls.filter(c => c.operation === "machine.call")
      .map(c => c.message as { op: string; params: { draft: ProbeDraft } }).filter(c => c.op.endsWith(suffix));
    await wizard(mk, world(w => Object.assign(w.machines[0].config, observed.patch.config)));
    expect(button("In the sandbox")?.getAttribute("data-why")).toBe("Docker servers run only without the sandbox");
    expect(why("Probe")).toBe("Confirm running without the sandbox first");
    await press("Probe");
    expect(calls(".probe")).toEqual([]);
    expect(text()).toContain(docker.package.identifier);
    expect(text()).not.toContain("null");
    await tick("Run without the sandbox");
    await press("Probe");
    expect(calls(".probe")[0].params.draft).toMatchObject({ package: docker.package, isolation: "none", noneConfirmed: true, environment: {}, arguments: {} });
    // Taking the consent back drops the probe.
    await tick("Run without the sandbox");
    expect(document.querySelector("[data-grants]")).toBeNull();
    await tick("Run without the sandbox"); await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Install");
    expect(calls(".install").map(c => c.params)).toEqual([{ draft: calls(".probe")[1].params.draft, probeId: PROOF, expectedRevision: "absent", allowedTools: ["plain"], readOnlyTools: [], allowedToolsConfirmed: true, readOnlyToolsConfirmed: true }]);
  });

  it("a contained package needs its own consent before probing without the sandbox", async () => {
    const { mk } = await wizard();
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Without the sandbox");
    expect(why("Probe")).toBe("Confirm running without the sandbox first");
    await tick("Run without the sandbox");
    await press("Probe");
    expect(mk.calls.probe[0]).toMatchObject({ isolation: "none", noneConfirmed: true });
  });

  it("validates names and arguments before probing", async () => {
    const mk = market();
    mk.answers.card = () => ({ ok: true, value: timeCard(plan({ arguments: [{ index: 0, name: "--root", required: true, format: "filepath", value: null }] })) });
    await wizard(mk, world(w => { w.machines[0].config.surfaces.mcp_servers[0].name = "time"; }));
    expect(text()).toContain("A server with this name is already in the list.");
    await type("Server name", "worker");
    expect(text()).toContain("This name is reserved.");
    await type("Server name", "my-time");
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    expect(why("Probe")).toBe("Enter --root.");
    await type("Argument --root", "relative/path");
    expect(text()).toContain("Enter an absolute path");
    await type("Argument --root", "/data/example-not-a-secret");
    expect(text()).toContain("Do not reuse this value in the server name or an argument.");
    await type("Argument --root", "/data");
    await press("Probe");
    expect(mk.calls.probe[0]).toMatchObject({ serverName: "my-time", arguments: { "0": "/data" } });
  });

  it("rejects a number the service cannot parse and probes once it is decimal", async () => {
    const mk = market();
    mk.answers.card = () => ({ ok: true, value: timeCard(plan({ arguments: [{ index: 0, name: "--count", required: true, format: "number", value: null }] })) });
    await wizard(mk);
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await type("Argument --count", "0x10");
    expect(text()).toContain("Enter a decimal number");
    await press("Probe");
    expect(mk.calls.probe).toEqual([]);
    await type("Argument --count", "1.5");
    await press("Probe");
    expect(mk.calls.probe[0]).toMatchObject({ arguments: { "0": "1.5" } });
  });

  it.each([["--log-level", "warning", "warn", "debug, info, warn, error"], ["--log-format", "yaml", "json", "text, json"]])("shows and enforces the Docker choices of %s", async (flag, bad, good, choices) => {
    const identifier = "docker.io/example/time:1.0.0";
    const docker = plan({ package: { registryType: "oci", identifier, version: null }, entry: { command: "docker", args: ["run", "-i", "--rm", identifier], env: {} },
      environment: {}, arguments: [{ index: 0, name: flag, required: false, format: "string", value: null }], missingInputs: { environment: [], arguments: [] }, requiredExecutables: ["docker"], cacheEnv: null, isolationChoices: ["none"], requiresNone: true });
    const mk = market();
    mk.answers.card = () => ({ ok: true, value: timeCard(docker) });
    await wizard(mk);
    await tick("Run without the sandbox");
    expect(text()).toContain(`one of ${choices}`);
    await type(`Argument ${flag}`, bad);
    expect(text()).toContain(`Use one of: ${choices}.`);
    await press("Probe");
    expect(mk.calls.probe).toEqual([]);
    await type(`Argument ${flag}`, good);
    await press("Probe");
    expect(mk.calls.probe[0]).toMatchObject({ arguments: { "0": good } });
  });

  it("requires both confirmations again when the displayed registry token changes", async () => {
    const { mk, s } = await wizard();
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    const next = "sha256:" + "d".repeat(64);
    s.emit(projection("2", world(w => Object.assign(w.machines[0].config, { mcpRegistryToken: next }))));
    await settled();
    expect(input("Confirm the allowed tools").checked).toBe(false);
    expect(input("Confirm the read-only tools").checked).toBe(false);
    await press("Install");
    expect(mk.calls.install).toEqual([]);
    await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools"); await press("Install");
    expect(mk.calls.install.map(r => r.expectedRevision)).toEqual([next]);
  });

  it("after a stale list nothing is sent again until the owner confirms the install again", async () => {
    const { mk } = await wizard();
    mk.answers.install = () => ({ ok: false, code: "revision_conflict", message: "Configuration changed; reload it before saving." });
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Install");
    await settled();
    expect(mk.calls.install).toHaveLength(1);
    expect(document.querySelector("[data-install-error]")?.getAttribute("data-install-error")).toBe("revision_conflict");
    expect(why("Install")).toBe("Confirm the allowed tools first");
    mk.answers.install = r => ({ ok: true, value: { name: r.draft.serverName, revision: "sha256:x", changed: true } });
    await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Install");
    expect(mk.calls.install).toHaveLength(2);
    expect(mk.calls.install[1].probeId).toBe(PROOF);
  });

  it.each([
    ["absent", "the server is not in the list"],
    ["occupied", "A server with this name is in the list, but this install was not confirmed."],
    ["unread", "the list could not be read"],
  ] as const)("an unknown install outcome is reconciled from the list (%s), never retried by itself", async (reconciled, shown) => {
    const { mk } = await wizard();
    mk.answers.install = () => ({ ok: false, code: reconciled === "absent" ? "not_installed" : reconciled === "occupied" ? "entry_unconfirmed" : "outcome_unknown", message: "", reconciled });
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Install");
    expect(text()).toContain(shown);
    expect(mk.calls.install).toHaveLength(1);
    if (reconciled === "unread") {
      expect(why("Install")).toBe("Check the server list first");
      await press("Check the list again");
      expect(mk.calls.reconcile).toHaveLength(1);
      expect(text()).toContain("the server is not in the list");
    }
    if (reconciled === "occupied") {
      expect(document.querySelector("[data-grants]")).toBeNull();
      await type("Server name", "new-name");
      expect(why("Probe")).toBe("Check the server list first");
      await press("Open the server list");
      expect(document.querySelector("[data-wizard]")).toBeNull();
    }
    expect(mk.calls.install).toHaveLength(1);
  });

  it("keeps an unread install unresolved through grant edits until the list is read", async () => {
    const { mk } = await wizard();
    mk.answers.install = () => ({ ok: false, code: "saved_list_unread", message: "", reconciled: "unread", saved: { name: "time", revision: `sha256:${"d".repeat(64)}`, changed: true } });
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Install");
    expect(document.querySelector("[data-install-error]")?.getAttribute("data-install-error")).toBe("saved_list_unread");
    // Editing the grants and confirming again does not open the install while the list is unread.
    await tick("Allow convert_time"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    expect(document.querySelector("[data-install-error]")?.getAttribute("data-install-error")).toBe("saved_list_unread");
    expect(why("Install")).toBe("Check the server list first");
    await press("Install");
    expect(mk.calls.install).toHaveLength(1);
    // The list can be read now: the saved entry is found and the wizard ends.
    mk.answers.reconcile = (_, saved) => ({ ok: true, value: saved! });
    await press("Check the list again");
    expect(mk.calls.reconcile).toHaveLength(1);
    expect(mk.calls.install).toHaveLength(1);
    expect(document.querySelector("[data-wizard]")).toBeNull();
  });

  it("keeps an unread write blocked across Cancel and a fresh wizard", async () => {
    const { mk } = await wizard();
    mk.answers.install = () => ({ ok: false, code: "outcome_unknown", message: "", reconciled: "unread" });
    await type("Server name", "first-name");
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret"); await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools"); await press("Install");
    await press("Cancel"); await press("Install package 1");
    expect(input("Value of EXAMPLE_TOKEN").value).toBe("");
    await type("Value of EXAMPLE_TOKEN", "different-value"); await press("Probe"); await press("Install");
    expect(why("Probe")).toBe("Check the server list first");
    expect(mk.calls.probe).toHaveLength(1);
    await press("Check the list again");
    expect(mk.calls.reconcile).toEqual(["first-name"]);
    expect(text()).toContain("the server is not in the list");
    await press("Probe");
    expect(mk.calls.probe).toHaveLength(2);
    expect(mk.calls.install).toHaveLength(1);
  });

  it("retains the pending write and its eventual receipt across Settings navigation", async () => {
    const { mk } = await wizard(), reply = deferred<Answer<InstallResult>>();
    const saved = { name: "time", revision: "sha256:" + "e".repeat(64), changed: true };
    mk.answers.install = () => reply.promise;
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret"); await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools"); await press("Install");
    await press("Back to results"); await press("Servers"); await press("Catalog");
    expect(text()).toContain("Installing…");
    await search("time"); await press("Open Time"); await press("Install package 1");
    expect(why("Probe")).toBe("Check the server list first");
    reply.resolve({ ok: false, code: "saved_list_unread", message: "", reconciled: "unread", saved });
    await settled();
    expect(text()).toContain("The install was saved");
    mk.answers.reconcile = (name, receipt) => {
      expect(name).toBe("time"); expect(receipt).toEqual(saved);
      return { ok: true, value: saved };
    };
    await press("Check the list again");
    expect(document.querySelector("[data-wizard]")).toBeNull();
    expect(mk.calls.reconcile).toEqual(["time"]);
    expect(mk.calls.install).toHaveLength(1);
  });

  it("rechecks an ambiguous install through the real port after navigation without resending it", async () => {
    const beforeToken = `sha256:${REV}`, afterToken = `sha256:${"d".repeat(64)}`;
    const settings = (token: string, servers: ReturnType<typeof newMcpServer>[]) => ({ ok: true, result: {
      config: { active: null, unavailable: "Unrelated settings refusal.", projects: {},
        revisions: { mcp_servers: token === "absent" ? 0 : parseInt(token.slice(7, 19), 16) }, surfaces: { mcp_servers: servers } },
      tokens: { mcp_servers: token }, connections: [],
    } });
    let snapshot = settings(beforeToken, [{ ...newMcpServer(), name: "docs" }]);
    const transport = scriptedTransport({
      "service.capabilities": () => ({ methods: ["machine.call"], machine: true }),
      "projects.list": () => [],
      "capabilities.get": () => capabilitiesWire(["capabilities.get", "project.snapshot"]),
      "machine.call": message => {
        const { op } = message as { op: string };
        if (op === "config.read") return snapshot;
        if (op === "config.mcp.marketplace.install") {
          snapshot = settings("absent", []); // indistinguishable from a refused MCP surface
          return { ok: false, code: "machine_outcome_unknown" };
        }
        throw Error("Unexpected operation");
      },
    });
    const real = createRealPort({ transport: transport.transport, actorId: "local-peer", registry: true, localCode: true });
    await real.query("capabilities.get", {});
    const [observed] = await real.query("machine.facts", {});
    const mk = market();
    Object.assign(mk.port, { install: real.marketplace!.install, reconcile: real.marketplace!.reconcile });
    await wizard(mk, world(w => Object.assign(w.machines[0].config, observed.patch.config)));
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret"); await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools"); await press("Install");
    expect(text()).toContain("the list could not be read");
    await press("Back to results"); await press("Servers"); await press("Catalog");
    expect(text()).toContain("the list could not be read");
    snapshot = settings(afterToken, [{ ...newMcpServer(), name: "time", command: "/usr/bin/uvx" }]);
    await press("Check the list again");
    expect(text()).toContain("A server with this name is in the list, but this install was not confirmed.");
    await search("time"); await press("Open Time"); await press("Install package 1");
    expect(why("Probe")).toBe("Check the server list first");
    const writes = transport.calls.filter(c => c.operation === "machine.call")
      .map(c => c.message as { op: string; params: InstallRequest }).filter(c => c.op === "config.mcp.marketplace.install");
    expect(writes.map(c => c.params.expectedRevision)).toEqual([beforeToken]);
  });

  it("an unread list after a stale one is not called read, and still sends nothing", async () => {
    const { mk } = await wizard();
    mk.answers.install = () => ({ ok: false, code: "conflict_list_unread", message: "", reconciled: "unread" });
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Install");
    expect(text()).toContain("nothing was written. It could not be read again");
    expect(text()).not.toContain("It was read again");
    expect(why("Install")).toBe("Check the server list first");
    expect(mk.calls.install).toHaveLength(1);
  });

  it("offers the next page of an empty page that has a continuation cursor", async () => {
    const { mk } = await open();
    mk.answers.search = p => ({ ok: true, value: p.cursor
      ? { cards: [{ id: TIME, title: "Time", description: "Found on the second page." }], nextCursor: null }
      : { cards: [], nextCursor: "page-2" } });
    await search("time");
    expect(text()).not.toContain("No servers match this search.");
    await press("Show more");
    expect(mk.calls.search[1]).toEqual({ query: "time", cursor: "page-2", limit: 30 });
    expect(text()).toContain("Found on the second page.");
    expect(button("Show more")).toBeUndefined();
  });

  it("renders and validates variables named like object properties, and sends each as its own key", async () => {
    const names = ["constructor", "__proto__", "toString"];
    const environment = Object.fromEntries(names.map(n => [n, { required: true, secret: false }]));
    const mk = market();
    mk.answers.card = () => ({ ok: true, value: timeCard(plan({ environment, missingInputs: { environment: names, arguments: [] } })) });
    await wizard(mk);
    for (const n of names) expect(input(`Value of ${n}`)).toBeTruthy();
    expect(why("Probe")).toBe("Enter __proto__.");
    for (const [i, n] of names.entries()) await type(`Value of ${n}`, `value-${i}x`);
    await press("Probe");
    expect(mk.calls.probe).toHaveLength(1);
    expect(Object.keys(mk.calls.probe[0].environment).sort()).toEqual([...names].sort());
    expect(Object.getOwnPropertyDescriptor(mk.calls.probe[0].environment, "__proto__")?.value).toBe("value-1x");
  });

  it("an expired or substituted proof sends the owner back to probing", async () => {
    const { mk } = await wizard();
    mk.answers.install = () => ({ ok: false, code: "mcp_marketplace_probe_required", message: "Probe again." });
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    await press("Install");
    expect(document.querySelector("[data-probe-error]")?.getAttribute("data-probe-error")).toBe("mcp_marketplace_probe_required");
    expect(document.querySelector("[data-grants]")).toBeNull();
    expect(button("Probe again")).toBeTruthy();
  });

  it("does not install over unsaved MCP changes", async () => {
    const { mk } = await wizard();
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    // Switch the existing server off in the list draft, then come back to the catalog.
    await press("Servers");
    input("docs enabled").click(); await settled();
    await press("Catalog");
    mk.answers.search = () => ({ ok: true, value: { cards: [{ id: TIME, title: "Time", description: "T." }], nextCursor: null } });
    await search("time"); await press("Open Time"); await press("Install package 1");
    await type("Value of EXAMPLE_TOKEN", "example-not-a-secret");
    await press("Probe");
    await tick("Allow plain"); await tick("Confirm the allowed tools"); await tick("Confirm the read-only tools");
    expect(why("Install")).toMatch(/^Save or discard your unsaved MCP server changes first/);
    await press("Install");
    expect(mk.calls.install).toEqual([]);
  });

  it("a paired device searches and reads cards but never probes or installs", async () => {
    const { mk } = await open(market(false));
    mk.answers.search = () => ({ ok: true, value: { cards: [{ id: TIME, title: "Time", description: "T." }], nextCursor: null } });
    await search("time");
    await press("Open Time");
    expect(why("Install package 1")).toBe("Probing and installing run only in the desktop app on the computer itself.");
    await press("Install package 1");
    expect(document.querySelector("[data-wizard]")).toBeNull();
    expect(mk.calls.probe).toEqual([]);
  });

  it("a remote machine offers no install either", async () => {
    const { mk } = await open(market(), world(w => { w.machines[0].kind = "remote"; }));
    mk.answers.search = () => ({ ok: true, value: { cards: [{ id: TIME, title: "Time", description: "T." }], nextCursor: null } });
    await search("time");
    await press("Open Time");
    expect(why("Install package 1")).toBe("Probing and installing run only in the desktop app on the computer itself.");
  });

  it("is machine-wide: with a project chosen the catalog tab says why it is off", async () => {
    const state = world(w => {
      w.projects.push({ id: "p", machineId: LOCAL_MACHINE_ID, name: "Cedar", repository: "/cedar", openBranch: "main", defaultBranch: "main" });
      w.machines[0].config.projects.p = { mcp: { servers: [], overrides: {} }, revisions: { mcp_servers: 0 } };
    });
    await open(market(), state, `/settings/machine/${LOCAL_MACHINE_ID}/orchestration/tools`);
    all("#m-scope-project .mi").find(b => b.textContent?.includes("Cedar"))!.click();
    await settled();
    const tab = all('[role="tab"]').find(t => t.textContent === "Catalog")!;
    expect(tab.getAttribute("aria-disabled")).toBe("true");
    expect(tab.getAttribute("data-why")).toBe("The catalog installs for the whole machine. Choose the machine instead of a project.");
  });
});

