# MCP Marketplace

Machine API contract (`mcp-marketplace-api` v1). All examples use fictitious
catalog records, values and tokens; substitute actual response tokens at runtime.

The Marketplace finds stdio MCP servers in the Official MCP Registry
(`registry.modelcontextprotocol.io/v0.1`), translates one pinned package into a
local registry entry, proves it starts and lists tools, and only then appends one
entry to the machine MCP registry with grants the owner confirmed. Catalog
metadata never grants anything and never runs anything. Only pinned npm and PyPI
stdio packages are eligible. Docker (OCI) rows remain visible without a plan or
install action; mixed cards keep their eligible alternatives and original package
indexes. This does not change manual MCP, including existing registry entries,
host Docker or package building.

The [built-in Workspace servers](../../project/packaging.md#built-in-workspace-mcp-servers)
are already installed and locked; their names are reserved in the Marketplace.

All four operations are `machine.call` operations: the request is
`{op, params}`, a success is `{ok:true, result}` and an application refusal is
`{ok:false, code, message}`. Messages are sanitized and never contain env values,
upstream bodies or tool stderr. Transport-level failures (admission, deadline,
disconnect) can instead be JSON-RPC errors or a bridge timeout with no
application result.

| Operation | Where | Writes |
| --- | --- | --- |
| `config.mcp.marketplace.search` | local and paired device | nothing |
| `config.mcp.marketplace.card` | local and paired device | nothing |
| `config.mcp.marketplace.probe` | local desktop only | private cache directory, no registry |
| `config.mcp.marketplace.install` | local desktop only | one registry entry |

A paired device receives the JSON-RPC error `remote_operation_refused` for probe
and install (`error.message` on the JSON-RPC tunnel); the client bridge can
reject the same operations before transmission. The search and card examples below
use the same request shape on both routes. The complete probe and install requests
below are admitted only on the local route. Manual `config.mcp.discover`, `config.save` and
`project.config.save` are unchanged. Probe and install are machine-wide: a
non-null `projectId` is refused.

## Search

Request `params`: `{query?, cursor?, limit?}`. `query` is a name substring, at
least 3 characters after trimming and at most 256 bytes. `cursor` is the opaque
`nextCursor` of a previous page, nonempty and at most 2,048 bytes. `limit` is 1–100, default
30. Control characters are refused.

```json
{"op":"config.mcp.marketplace.search","params":{"query":"time","limit":30}}
```

```json
{"ok":true,"result":{"cards":[{"id":{"name":"io.example/time","version":"2026.11.27"},
  "title":"Time","description":"Time and timezone conversion."}],
  "nextCursor":"example-page-2"}}
```

Always searches `version=latest`. Request the next page by repeating the same
query with the returned `nextCursor`; `null` means the last page.

```json
{
  "op": "config.mcp.marketplace.search",
  "params": {
    "query": "time",
    "limit": 30,
    "cursor": "example-page-2"
  }
}
```

```json
{
  "ok": true,
  "result": {
    "cards": [],
    "nextCursor": null
  }
}
```

## Card

Request: `{id:{name,version}}`. The service requests the exact encoded name and
version and rejects a response for a different id. `name` is at most 255 bytes,
with exactly two slash-separated components; each starts with an ASCII
alphanumeric and contains only ASCII alphanumerics or `-._`. `version` is
nonempty, at most 128 bytes, with no control characters, and cannot be `.`,
`..` or `latest`. A card may contain at most 32 package rows.

```json
{
  "op": "config.mcp.marketplace.card",
  "params": {
    "id": {
      "name": "io.example/time",
      "version": "2026.11.27"
    }
  }
}
```

```json
{"ok":true,"result":{"id":{"name":"io.example/time","version":"2026.11.27"},
  "title":"Time","description":"Time and timezone conversion.",
  "unavailableReason":null,
  "packages":[{"index":0,"plan":{
    "planRevision":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "package":{"registryType":"pypi","identifier":"mcp-server-time","version":"2026.11.27"},
    "entry":{"command":"uvx","args":["--no-config","--isolated","--no-python-downloads","--default-index",
      "https://pypi.org/simple","--from","mcp-server-time==2026.11.27","--","mcp-server-time"],"env":{}},
    "environment":{"EXAMPLE_TOKEN":{"required":true,"secret":true}},
    "arguments":[{"index":0,"name":"--example","required":false,"format":"string","value":null}],
    "missingInputs":{"environment":["EXAMPLE_TOKEN"],"arguments":[]},
    "requiredExecutables":["uvx","python3"],"cacheEnv":"UV_CACHE_DIR",
    "isolationChoices":["contained","none"],"noneRequiresConsent":true,
    "requiresNone":false}}]}}
```

The `entry` preview holds no local cache path, env value or grant; `format` is
`string`, `filepath`, `number` or `boolean`. An argument row carries
`"repeated": true` only for the one supported repeatable shape (see below); the
key is absent otherwise. Echo the card `id`, selected `package`, `planRevision` and row `index` (as
`packageIndex`) in the probe draft. A
package row is exactly `{index, plan}` when supported and exactly
`{index, unavailableReason}` (no `plan` key) when it cannot be installed; a
supported row never has an `unavailableReason` key. The card-level
`unavailableReason` is always present and is `null` when at least one package is
supported. A remote-only (HTTP) record returns it at card level with no
endpoints or headers. Example for `config.mcp.marketplace.card`:

```json
{
  "op": "config.mcp.marketplace.card",
  "params": {
    "id": {
      "name": "io.example/remote-time",
      "version": "1.0.0"
    }
  }
}
```

```json
{
  "ok": true,
  "result": {
    "id": {
      "name": "io.example/remote-time",
      "version": "1.0.0"
    },
    "title": "Remote Time",
    "description": "HTTP only.",
    "unavailableReason": "remote_only",
    "packages": []
  }
}
```

Example of a card with a rejected package row:

```json
{
  "ok": true,
  "result": {
    "id": {
      "name": "io.example/too-many-inputs",
      "version": "1.0.0"
    },
    "title": "Too Many Inputs",
    "description": "33 package environment descriptors.",
    "unavailableReason": "no_supported_package",
    "packages": [
      {
        "index": 0,
        "unavailableReason": "unsupported_package_metadata"
      }
    ]
  }
}
```

Card-level reasons: `remote_only` (only HTTP remotes, no packages),
`no_packages` (neither packages nor remotes), `no_supported_package` (every
package row is unavailable), `null`. Package-level reasons: `invalid_package`
(malformed package record), `stdio_required` (transport is not stdio),
`invalid_package_pin` (missing, ambiguous or unpinned version/identifier),
`unsupported_registry` (registry type other than npm or PyPI, including Docker/OCI),
`unsupported_registry_base` (non-default registry base URL),
`unsupported_package_metadata` (unsupported runtime hint, more than 32 runtime or package arguments, or more than 32 package environment descriptors),
`unsupported_environment` (unsupported or duplicate environment name),
`unsupported_runtime_argument` (runtime argument outside the supported list) and
`unsupported_package_argument` (secret, complex or unsupported package argument).
An `npx` or `uvx` plan may have at most one repeatable package argument. It
must be a required positional `filepath` with no catalog value (for example
the Filesystem server's allowed directory). The owner supplies exactly one
directory, passed as one literal argv element; the plan offers only
`isolationChoices: ["contained"]`. Optional, multiple, named, literal or non-path
repeatable arguments return `unsupported_package_argument`.
The preview `args` contain launcher arguments and any accepted catalog-literal
package arguments, but omit owner-entered argument values and local cache paths. Unsupported shapes (ambiguous pins, unsupported registry
types or runtime metadata, secret or complex command-line arguments) fail closed with a reason, not a guess.

Supported launchers (each displayed token is a separate argv element):

- npm (`npx` and `node`): `npx --yes --prefix=/proc/self --userconfig=/dev/null --globalconfig=/proc/self/root/dev/null --registry=https://registry.npmjs.org -- IDENTIFIER@VERSION`.
  Probe and the saved launch use the same fixed Linux procfs prefix for npm's
  project lookup; it cannot hold a project `.npmrc` or local `node_modules`.
  Two distinct paths to the null device suppress user and global config.
  `npm_config_cache` points separately to the writable package-specific leaf.
  Removing only the global-location flag would still let npm look for project
  configuration under the writable prefix. Keeping that flag makes npm 11.11.0
  treat execution as global and breaks a first install from an empty cache.
  Previously saved entries retain their arguments; remove and reinstall an
  older catalog entry to use the updated launcher.
- PyPI (`uvx` and `python3`): `uvx --no-config --isolated --no-python-downloads --default-index https://pypi.org/simple --from IDENTIFIER==VERSION -- IDENTIFIER`.
  The local launch sets `UV_CACHE_DIR` to the leaf and `UV_LINK_MODE=copy`.

## Probe

Request: `{draft}`. Complete local request using the supported card above:

```json
{"op":"config.mcp.marketplace.probe","params":{
  "draft":{"id":{"name":"io.example/time","version":"2026.11.27"},
    "packageIndex":0,
    "package":{"registryType":"pypi","identifier":"mcp-server-time","version":"2026.11.27"},
    "planRevision":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "serverName":"time",
    "isolation":"contained",
    "noneConfirmed":false,
    "environment":{"EXAMPLE_TOKEN":"example-not-a-secret"},
    "arguments":{"0":"value"}}}}
```

`serverName` matches `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$`; the exact names
`cortex`, `coordinator` and `worker` are reserved. `packageIndex` is 0–31;
`planRevision` is the returned 64 lowercase hex digits, without a prefix.
`isolation` is `contained` or `none`; set `noneConfirmed` to true only after the
owner's separate opt-out.
`environment` maps declared names to strings and
`arguments` maps decimal argument indexes to non-secret strings; each map has
at most 32 entries and defaults to empty. Environment values are at most 16,384
bytes, may not contain NUL, and cannot be empty for required names. Do not
supply unknown arguments or overwrite a catalog literal. Argument values are
nonempty, at most 1,024 bytes, must not start with `-`, and contain only ASCII
alphanumerics or `._-/:+`. `filepath` must be absolute, `number` finite, and
`boolean` exactly `true` or `false`. Unknown fields and direct executable, cache or grant inputs are
refused. The value of a repeated directory argument must be an existing
directory written exactly as its canonical path (no symbolic link, trailing slash
or `.` part) that is not, does not contain and does not directly hold private or
Cortex state (for example `/`, the home directory or a folder with `.git`).
It must not equal, contain or be inside the writable package cache.
Otherwise probe and install refuse with `mcp_marketplace_invalid_draft`. `none`
is refused for such a plan with `mcp_marketplace_unsupported_containment`.

Direct or stale Docker/OCI drafts are refused with
`mcp_marketplace_plan_changed` before the probe reads the card or looks up
executables, and before install looks up proof, applies grants or writes the
registry. For eligible drafts, the service re-reads the exact card at probe, requires the same package and
`planRevision`, validates the reconstructed entry with the attachment loader,
checks that the executables exist on the owner's tool path, creates the private
cache and starts the server under the chosen isolation. It sends only
initialize and tools/list; no tool is called and the registry is not written.

```json
{"ok":true,"result":{"probeId":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","expiresInSeconds":600,
  "tools":[{"name":"convert_time","hint":"read"},{"name":"reset","hint":"destructive"}]}}
```

`hint` is `"read"`, `"destructive"` or `null` and is data only. An empty,
duplicate or malformed tool list is a failure, not a probe. Each tool must
include an object `inputSchema`, as required by the installed relay.

Cache and grants: for `npx` and `uvx` the leaf
`$XDG_CACHE_HOME/<channel namespace>/mcp-marketplace/<package digest>` (fallback
`$HOME/.cache`) is the only absolute write grant in contained mode, and the only
read grant apart from a repeated directory argument. That directory is added to
`read_paths` only: the sandbox lets the server read it but not write it. At
session start a missing directory means the server is not offered, and one that
became a symbolic link or moved into the project withholds it.
Contained mode shares the host network: it is not egress
control. A `none` entry runs uncontained as the owner. Never send env values to
a paired device or the registry catalog, put them in argv, or log the draft.

Deadlines: probe has two dedicated helper slots and a 120-second service budget
from acceptance through the response frame (118 seconds of work, the rest for
cleanup and framing). The desktop bridge allows 125 seconds for this one request.
Search, card, install and every other operation keep their existing 30-second
limit. A disconnected caller cannot reuse the old connection; a probe already
running finishes its bounded attempt so cleanup runs.

Errors: `mcp_marketplace_invalid_request`, `mcp_marketplace_invalid_draft`,
`mcp_marketplace_plan_changed`, `mcp_marketplace_none_consent_required`,
`mcp_marketplace_unsupported_containment`, `mcp_marketplace_executable_missing`,
`mcp_marketplace_cache_unavailable`, `mcp_marketplace_probe_empty`,
`mcp_marketplace_probe_failed`, `mcp_marketplace_probe_timeout`,
`mcp_marketplace_probe_cleanup_unconfirmed`. Probe re-reads the card, so every
read error listed under "Read errors" (for example `mcp_marketplace_not_found`,
`_timeout`, `_rate_limited`, `_curl_missing`) can also be returned, as can the
helper errors `machine_busy` and `machine_tool_timeout`. Plan, consent and executable checks
run before any process starts. `plan_changed` means re-read the card.
`probe_cleanup_unconfirmed` means the probe could not confirm that the local
process stopped. It grants no permission to install and is not retried
automatically.

The paired-device tunnel refuses the same probe request before processing its
`draft`. The JSON-RPC reply has `error.message: "remote_operation_refused"`,
not an application `ok:false` result. Install is gated the same way.

## Install

Use the exact successfully probed draft and its proof ID:

```json
{"op":"config.mcp.marketplace.install","params":{
  "draft":{"id":{"name":"io.example/time","version":"2026.11.27"},
    "packageIndex":0,
    "package":{"registryType":"pypi","identifier":"mcp-server-time","version":"2026.11.27"},
    "planRevision":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "serverName":"time",
    "isolation":"contained",
    "noneConfirmed":false,
    "environment":{"EXAMPLE_TOKEN":"example-not-a-secret"},
    "arguments":{"0":"value"}},
  "probeId":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "expectedRevision":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "allowedTools":["convert_time"],
  "readOnlyTools":["convert_time"],
  "allowedToolsConfirmed":true,
  "readOnlyToolsConfirmed":true}}
```

```json
{
  "ok": true,
  "result": {
    "name": "time",
    "revision": "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
    "changed": true
  }
}
```

`allowedTools` is a unique, nonempty list of tools the probe observed.
`readOnlyTools` is a unique, explicit subset of it and may be empty. Both
booleans must be true and reflect separate owner confirmations; annotation hints
never fill either list.

Read the machine MCP registry revision with this raw JSON-RPC request:

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "machine.call",
  "params": {"op": "config.read", "params": {}}
}
```

Successful response excerpt when the registry does not exist (unrelated fields omitted):

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": {
    "ok": true,
    "result": {
      "tokens": {"mcp_servers": "absent"},
      "config": {"revisions": {"mcp_servers": 0}}
    }
  }
}
```

Set `expectedRevision` to the string at `result.result.tokens.mcp_servers` in
the raw JSON-RPC response, or `result.tokens.mcp_servers` after unwrapping the
outer JSON-RPC `result`. It is `absent` or `sha256:<64 lowercase hex>`.
Do not use the numeric projection: `result.result.config.revisions.mcp_servers`
on the wire, or `result.config.revisions.mcp_servers` after unwrapping.

The proof from probe is in memory per service, expires after ten minutes, may be
evicted when more than sixteen are retained, is bound to the exact draft, and is
consumed on success. Install uses the validated plan without contacting the
registry, rechecks the launch identity and cache, then uses the normal owner
lock, revision check and atomic writer to append exactly one entry, preserving
others. It fails if the name exists and stores the containment mode explicitly.
Ordinary workers receive `allowedTools`; the coordinator and read-only roles are
limited to `readOnlyTools`. No restart is needed: each session start re-reads the
owner registry files and both launches the new entry and authorizes its tool
calls from that same read, so an entry installed after the project was opened is
attached to the next eligible session.

Errors: `mcp_marketplace_probe_required` (absent, expired or substituted proof),
`mcp_marketplace_grants_unconfirmed`, `mcp_marketplace_grants_invalid`,
`mcp_marketplace_name_taken`, `invalid_expected_revision`, `revision_conflict`
(stale registry, nothing written), `mcp_marketplace_install_failed`, plus draft,
cache, executable, timeout and busy failures. After `revision_conflict`, refresh
the registry revision and have the owner confirm the retry while the proof is
still current. If the proof expired or the draft changed, probe again.

`machine_outcome_unknown` is an application refusal that may follow a completed
rename if syncing the parent directory fails. Unlike `revision_conflict`, it is
not evidence that nothing was written. After this refusal or a lost reply, read
the machine registry and reconcile the target entry before retrying. Do not
retry if the intended entry is already present; surface any different entry for
owner reconciliation. If the entry is absent, use the fresh token and get owner
confirmation; re-probe if the proof is no longer usable.

Stale request example: the registry already exists, but this client still has
`absent` from a prior read. Assume the proof is current and the name is unused.

```json
{"op":"config.mcp.marketplace.install","params":{
  "draft":{"id":{"name":"io.example/time","version":"2026.11.27"},
    "packageIndex":0,
    "package":{"registryType":"pypi","identifier":"mcp-server-time","version":"2026.11.27"},
    "planRevision":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "serverName":"time",
    "isolation":"contained",
    "noneConfirmed":false,
    "environment":{"EXAMPLE_TOKEN":"example-not-a-secret"},
    "arguments":{"0":"value"}},
  "probeId":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "expectedRevision":"absent",
  "allowedTools":["convert_time"],
  "readOnlyTools":["convert_time"],
  "allowedToolsConfirmed":true,
  "readOnlyToolsConfirmed":true}}
```

```json
{
  "ok": false,
  "code": "revision_conflict",
  "message": "Configuration changed; reload it before saving."
}
```

## Read errors (search and card)

`mcp_marketplace_invalid_request`, `mcp_marketplace_curl_missing`,
`mcp_marketplace_timeout`, `mcp_marketplace_response_limit`,
`mcp_marketplace_invalid_response`, `mcp_marketplace_unavailable`,
`mcp_marketplace_not_found`, `mcp_marketplace_rate_limited`. Catalog transfers
use only `/usr/bin/curl` (no shell, cleared environment, HTTPS only, no
redirects, no curlrc), a 2 MiB response limit and a ten-second transfer limit
inside the 30-second operation limit.

## Verification

The offline Rust tests cover the cold launch plan, cache preparation and grants
with a stand-in peer. An opt-in offline test uses installed npm and a local
fixture tarball to check that probe and attachment ignore npm config markers.
A separate opt-in test starts with no cache leaf, downloads the exact Filesystem
2.4.1 package from the public npm registry, and verifies a contained probe, save,
fresh attachment and one permitted `list_directory` call on a disposable fixture.
It needs installed npm/Node and registry access, but uses no model or desktop.

Use the [Marketplace desktop qualification procedure](../../project/verification.md#mcp-marketplace-qualification-matrix)
for the four Time and Filesystem cells. Marketplace smoke and drive omit
Docker preflight and verify an exact-archive receipt from a separate Docker-backed
packaging check. Ordinary host diagnostics are unchanged.

A desktop tool-call check must bind the exact tool and argument object to one
authorized call, complete reply and terminal answer on the same task and
session. Compare the known argument object against `arguments_digest_v1`:
SHA-256 over the UTF-8 domain prefix `cortex:mcp-arguments:v1` followed by a NUL
byte and recursively key-sorted compact JSON of the argument object. An absent
or non-object value has no argument digest. Keep the full parsed-params digest
separate: it binds request identity and includes any other params fields.
Neither a matching reply nor a completed task establishes exact input on its
own. Older evidence without a captured argument digest cannot be backfilled
from the full digest.

## Risks

A pinned version is not package authentication: it does not lock transitive
dependencies or prove what the launcher downloads. Probe and the installed
server execute publisher code as the owner. The existing Landlock/seccomp
attachment boundary does not control the network. Choosing `none` runs
uncontained and needs the owner's explicit consent before probe and install.
Exact configured env values are suppressed in
attachment exit diagnostics; transformed fragments in untrusted tool output
are not recognized. Env values live in the existing private registry file and the
read view shows presence only. See [permissions and
containment](../permissions-and-containment/index.md#external-mcp) and
[configuration](../../configuration.md#mcp-marketplace).

