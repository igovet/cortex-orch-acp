# Automated test matrix and CI commands

> Status: migrated from the former ACP reference and rewritten for the Rust-only product on 2026-11-16. The Python test tree (`tests/test_*.py`, `conftest.py`, `pytest.ini`, `.venv`) was removed; Rust, Node and shell checks remain. Claims without a source path are unverified until reviewed.

This page documents the no-paid automated suite and its limits. Use the [fast web loop](verification.md#fast-workspace-web-loop) for functional checks. The [standalone Workspace Dev desktop checks](verification.md#standalone-cortex-workspace-desktop) require exact-archive smoke, a separate owner-host Dev installation and one short authorized paid light-model scenario when the stated packaging, shell, installation or service-integration criteria apply, or the owner requests them. Paid Paseo checks still require an explicit owner request naming `cli` or `desktop` and use the isolated dev Paseo environment. See [verification](verification.md) for per-surface commands.

The suites cover settings-only routing, exact model-policy validation and profile management alongside deterministic DAG scheduling, authenticated file/command/external MCP gateways, mandatory review, exact revision verification, steering, bounded recovery and unfiltered transcript replay. Historical paid qualification used the then-configured routes in an isolated test project; it is not evidence for current settings or a production route. The paid probes were not used in that campaign.

## Build profile

Debug and test builds keep only line tables (`[profile.dev] debug = "line-tables-only"`, dependencies without debuginfo, root `Cargo.toml`), so backtraces keep file and line. Full debuginfo had made each test binary about 500 MB, 79% of it debug sections, and a full run wrote 20-30 GB (2026-11-21).

## Where the tests are

| Surface | Location | Command |
| --- | --- | --- |
| Store, lifecycle, scheduler, routing, recovery, publication | `crates/cortex-core/tests`, unit tests in `crates/cortex-core/src` | `cargo test --locked --offline -p cortex-core` |
| Engine sessions, MCP gateway, permissions, tool schemas, instruction catalogue | `crates/cortex-engine/tests` | `cargo test --locked --offline -p cortex-engine` |
| ACP ingress: startup, schema, incoming journeys, Codex runtime and trust | `crates/cortex-acp/tests` | `cargo test --locked --offline -p cortex-acp` |
| Native host, settings, catalogue, routing, desktop journeys | `crates/workspace-service/tests` | `cargo test --locked --offline -p workspace-service` |
| Remote access: pairing, durable approval and fail-closed revoke (failed registry save), damaged-state refusal, tunnel, refusal, restart, file permissions, link format, version probe and incompatible-version refusal (loopback only, no relay) | `crates/workspace-remote/tests`, `crates/workspace-service/tests/remote.rs` and the `remote_policy` unit tests | `cargo test --locked --offline -p workspace-remote`, `cargo test --locked --offline -p workspace-service --test remote`, `cargo test --locked --offline -p workspace-service --lib remote_policy` |
| Request allowlist and bridge, desktop and phone profiles; the Android app's native side | `crates/workspace-client`, `apps/cortex-workspace-android/src-tauri` | `cargo test --locked --offline -p workspace-client -p cortex-workspace-android` |
| Workspace wire contract | `crates/workspace-protocol/tests`, `packages/workspace-contract/test.mjs` | `cargo test --locked --offline -p workspace-protocol`, `node packages/workspace-contract/test.mjs` |
| Paseo store readers, Settings API, setup, channel settings | `crates/cortex-paseo-tools/tests` | `cargo test --locked --offline -p cortex-paseo-tools` |
| Generators, package identity, runtime payload, markdown links | `crates/cortex-xtask/tests/repo.rs` | `cargo test --locked --offline -p cortex-xtask` |
| Paseo plugin | `integrations/paseo/server`, `integrations/paseo/client` | `npm --prefix integrations/paseo run typecheck` and the `test:*` scripts |
| Workspace UI and domain | `packages/workspace-ui/test`, `packages/workspace-domain/test`, `apps/cortex-workspace-desktop/test` | `npm --prefix <dir> run test` |
| Workspace Dev extracted archive (manual, no paid calls) | exact local Dev `.deb` (manifest SHA-256, bundled engines), extracted with private Dev XDG roots and the owner's real HOME, keyring and logins; private Xvfb or the owner's display; XTEST and screenshot; unobserved steps exit 3 | `bash scripts/qualify-dev-deb.sh probe` (host facts, no build), then `bash scripts/qualify-dev-deb.sh smoke --archive newest` or `smoke` (see [desktop verification](verification.md#standalone-cortex-workspace-desktop)); not part of `test-fast` or the installed-package gate |
| Environment preflight, rule files (no default protection), build hygiene | `native_preflight` unit tests, `crates/cortex-core/tests/steering.rs`, `crates/cortex-core/tests/recovery_context.rs`, the `rule_files_are_writable` test in `native_project`, the `builds` unit tests | `cargo test --locked --offline -p workspace-service --lib -- native_preflight rule_files_are_writable`, `cargo test --locked --offline -p cortex-core --test steering --test recovery_context`, `cargo test --locked --offline -p cortex-xtask --bin cortex-xtask builds` |
| Workspace busy state | `tests/workspace-busy.test.ts` | its Vitest config `tests/workspace-busy.vitest.config.ts` |

Run Rust tests under `umask 022` with `~/.cargo/bin/cargo`, `--locked --offline`, GNU `timeout` and sequentially.

The default `native_desktop` target runs the external MCP terminal-answer journey
with scripted Codex and Claude adapter peers. It checks one authorized call, one
recorded result and one completed direct answer per route, with the argument and
full parameter digests verified separately. This is not real-model or rendered
UI evidence. To run only this journey:

```bash
umask 022
timeout --kill-after=5 900 ~/.cargo/bin/cargo test --locked --offline -p workspace-service --test native_desktop -- terminal-mcp-probe
```

The orchestration journeys of a local handoff and of a review repair run as explicit modes, with scripted no-paid peers and disposable stores. `native_desktop -- handoff-pump-probe` and `-- handoff-pump-interrupt-probe` drive the real runtime pump: a failed producer is handed to a different role while an independent branch keeps its running assignment and the consumer starts after the replacement completes; an interrupted coordinator records the one allowed fallback and assigns nothing twice. `native_sessions -- local-handoff`, `-- review-cross-branch` and `-- review-rebind-limit` (all three: `-- release-journeys`) cover the session-level handoff, an A+B review repair with a fresh independent review, and the second misbound review finding that falls back to repairing every branch. A journey that cannot run because the verification sandbox is unavailable is a non-pass (exit 3) in every invocation, including the default `native_sessions` run; `CORTEX_TEST_RELEASE_JOURNEYS_UNAVAILABLE=1` forces that outcome to observe it.

The waiting branches shown in the task view run through a real service restart: `native_desktop -- waits-restart-handoff-probe` (the coordinator's handoff turn stays open while the producer's branch and its dependent wait; a started handoff is not replayed after the restart and ends its wait with its one recorded fallback) and `-- waits-restart-outage-probe` (a supported host is unreachable, so the producer's branch waits for a scheduled recheck that survives the restart unchanged). Each reads the task through the service's own `tasks.get`, `tasks.page` and `tasks.board` replies before the restart, after it, and after the owner closes the task, requires the board and the task pages to carry the same waits as the detail (the window never reads the detail), and, with `CORTEX_WAITS_RESTART_EVIDENCE` naming a directory, writes the replies to `waits-restart-<variant>.json`. `packages/workspace-ui/test/orchestration-owner-view.test.tsx` renders those recorded replies through the real port and the real screens when the same variable is set; without it those two tests are skipped, which the release record reports as not run.

The broker suite forces a random token whose first byte is `-`, then checks that the stdio relay still connects and advertises tools. It also checks an MCP child that exits before `tools/list` and prompt-level error classification.

Focused no-paid checks for routing and delegation are the `cortex-core` routing/scheduler tests, the `workspace-service` `routing_management`, `native_routes`, `settings_view`, `defaults_profiles` and `mcp_management` tests, and the `cortex-engine` `instruction_catalogue` and `gateway` tests. They cover configured grants versus session attachments, role/engine filtering, bounded sanitized summaries, composed prompts, source-bound exact model and effort, owner pins, policy/support conflicts before worker prompts, and plan/retry/fix propagation, using fake engines. Scripted reasoning does not establish real-model delegation choices, and none of these establishes rendered settings UI behavior, production migration or a paid engine result. Positive fixtures must write the minimum exact owner policy into disposable project or HOME/XDG roots; no global production template or unknown-model enablement is permitted.

The separate namespace visibility cases require working user namespaces and remain explicit fail-closed outcomes when unavailable; fixtures are not relocated to pass (see [verification](verification.md#native-command-namespace-checks)).

## Owner-approved project CI

The project release tests use disposable Git projects and an offline GitHub
response fixture. The core tests exercise owner approval, replay and explicit
rollback, exact CI receipt binding, and invalidation after reopen. Workspace
service tests cover policy discovery, the raw Git tree and index comparison,
and failed or incomplete GitHub evidence. Desktop bridge tests cover the
local-origin and paired-phone boundaries.

```bash
timeout --kill-after=5 600 ~/.cargo/bin/cargo test --locked --offline -p cortex-core --test project_release
timeout --kill-after=5 600 ~/.cargo/bin/cargo test --locked --offline -p workspace-service --lib -- project_release github_release_evidence release_discovery
timeout --kill-after=5 600 ~/.cargo/bin/cargo test --locked --offline -p workspace-client project_release
```

## Local plugin prerequisites

Before the default suite, run sequentially:

```
npm --prefix integrations/paseo ci
npm --prefix integrations/paseo run typecheck
```

The local fake endpoint needs the locked `ws` and `@getpaseo/protocol/messages` imports. Plugin test scripts require Node support for `--experimental-strip-types`. Missing startup output is a failure, never a successful binding or a skip; see [verification sequencing](verification.md#sequencing).

## Focused Paseo plugin checks

Run these no-paid scripts after the local prerequisites above:

```
npm --prefix integrations/paseo run test:display
npm --prefix integrations/paseo run test:terminal-status
npm --prefix integrations/paseo run test:command-stop
```

Select `test:display` for worker display, assignment-prompt and activity models; `test:terminal-status` for terminal outcome reconciliation; and `test:command-stop` for command list/stop RPC and client state. They are not rendered GUI checks.

The Paseo store readers (worker history, worker results, command-stop, pipeline, project root, task binding) are Rust: `crates/cortex-paseo-tools` serves them for the `cortex-acp` launch, and `server/store-reader.ts` runs it. After changing either side, run both, sequentially:

```
timeout 900 cargo test --locked --offline -p cortex-paseo-tools
npm --prefix integrations/paseo run test:store-reader
```

The cargo parity tests compare the Rust binary byte-for-byte with golden outcomes recorded once from the former Python readers and Python management API (`tests/parity-golden.json`, `tests/config-parity-golden.json`) on fixture format-12 stores and fixture homes. The test needs no Python, and the oracle can no longer be re-run. `tests/config_parity.rs` (with `tests/config_parity/workflows.rs`) covers each read, request-shape refusal and write workflow of `cortex-paseo-tools config` (defaults, routing, MCP servers, connections, profiles, default preset, project ceiling, catalogue refresh, discovery and onboarding: successes, read-back, stale revisions and validation refusals); only the two native message texts declared by the reused producers' fixtures are accepted as differences, and only timestamps (plus revisions derived from timestamped documents) are normalized. It also checks that the documented native limits refuse with `config_api_unavailable` and change no file. `test:store-reader` needs the `cortex-paseo-tools` debug build the cargo test leaves in `target/debug`, and additionally drives each operation class through the real plugin handlers with `PATH` emptied.

For native queue/edit/send/retry or provider-delivery changes, discover the installed Metro bundle read-only, then supply that exact path:

```
find /opt/Paseo/resources/app-dist/_expo/static/js/web -maxdepth 1 -name 'index-*.js' -print
npm --prefix integrations/paseo run test:native-queue -- /absolute/path/from/discovery/index-HASH.js
```

An absent, ambiguous or incompatible bundle is a blocker, not a skipped pass. This executes selected installed helpers with stand-ins and the Cortex provider; it does not launch or modify Paseo, prove pixels/focus, or make a paid call. See the [complete plugin inventory](verification.md#paseo-plugin-integrationspaseo) for the other scripts and the installed-question component check.

## The non-paid default command

Run the fixed entry point from the checkout (also supported when tracked files are read-only):

```
scripts/cortex-xtask.sh test-fast
scripts/cortex-xtask.sh test-fast --list
scripts/cortex-xtask.sh test-fast --affected BASE
scripts/cortex-xtask.sh test-fast --affected BASE --list
```

`--affected BASE` is opt-in; the default plan is unchanged and stays the complete suite. It diffs against the merge base with `BASE` (tracked and non-ignored untracked changes, both sides of renames) and uses locked, offline `cargo metadata` to test only the changed workspace packages and their reverse dependencies. The `build` step always remains, and a change limited to Rust test files omits the JavaScript steps. It falls back to the full plan, announced on stderr, for shared paths (manifests, tooling, non-Rust files), unclassified paths, no observed change, a directly affected package the runner does not test, or any discovery failure. It cannot be combined with `--only` or `--skip`; `--list` previews the selection. Selection logic is covered by unit tests in `crates/cortex-xtask/src/testrun_affected.rs`; no whole-suite timing is claimed.

Two wait tests in `native_runtime.rs` (`pump_tests`) advance Tokio virtual time instead of sleeping, and the former `channel_identity`, `contract` and `native_core` protocol test programs are one `protocol` integration test: filter with `cargo test -p workspace-protocol --test protocol MODULE::TEST`.

`test-fast` is the Rust `cortex-xtask` command. It checks `timeout --version` on the invoking `PATH` and falls back to `gnutimeout --version` if needed. Only a successful GNU coreutils version probe qualifies; the runner uses that exact executable with `--kill-after=5`. No step runs in parallel with another:

| Step | Directory | Command | Bound |
| --- | --- | --- | --- |
| `build` | checkout | `cargo build --locked --offline -p cortex-acp -p cortex-paseo-tools -p workspace-service` | 900 s |
| `cargo` | checkout | `cargo test --locked --offline` for `workspace-protocol`, `cortex-core`, `cortex-engine`, `workspace-service`, `cortex-acp`, `cortex-paseo-tools`, `cortex-xtask` | 900 s |
| `desktop` | checkout | `cargo test --locked --offline -p cortex-workspace-desktop --no-default-features` | 900 s |
| `ui` | `packages/workspace-ui` | `npx --no-install vitest run --testTimeout=60000` | 600 s |
| `remote` | checkout | `cargo test --locked --offline -p workspace-remote -p workspace-client -p cortex-workspace-android` | 900 s |
| `desktop-ui` | `apps/cortex-workspace-desktop` | `npx --no-install vitest run --testTimeout=60000` | 600 s |
| `phone-ui` | `apps/cortex-workspace-android` | `npx --no-install vitest run --testTimeout=60000` (the Android app's shell test) | 600 s |
| `paseo-typecheck` | `integrations/paseo` | `npm run typecheck` | 600 s |
| `paseo-<name>` | `integrations/paseo` | one per `test:*` script in `package.json`, except `test:installed-questions` and `test:native-queue`, which need the explicitly supplied installed Metro bundle path described above | 180 s each |

`--only NAMES` and `--skip NAMES` take comma-separated step names; an unknown name fails. Any nonzero step makes the final exit nonzero, while later steps still run. The runner points `HOME` and `XDG_CONFIG_HOME`/`XDG_STATE_HOME`/`XDG_CACHE_HOME` at a fresh private scratch directory outside Git, keeps `CARGO_HOME`/`RUSTUP_HOME`, sets `CORTEX_WORKSPACE_CHANNEL=dev`, removes `CORTEX_WORKSPACE_RELEASE_AUTHORIZED` and points `WORKSPACE_TEST_SERVICE_BINARY` at `target/debug/workspace-service` for the `cargo` and `desktop` steps; no dependencies are installed by the runner. The `build` step rebuilds the service those tests launch, so an older build is never tested. A missing prerequisite (`cargo`, `npm`/`npx`, installed `node_modules`, GNU `timeout`) exits 2 with an explicit message, never a silent skip. Test steps inherit the invoking shell's `TMPDIR`. If `/tmp` is out of quota, choose a writable absolute temporary directory with sufficient space (for example `TMPDIR=/var/tmp` where available). Keep `HOME` and `TMPDIR` of the invoking shell outside **every** git repository, ancestors included: the storage guards refuse to treat a directory inside a checkout as a user home, and a scratch home under a dotfiles repository produces false failures far from their cause.

On failure, Rust test steps emit at most 32 validated test names from the libtest failure summary. If Cargo identifies an unsuccessful test executable without a test name, the runner reports its basename. These markers supplement the step exit code and timing. Compilation errors and failures without an identifiable test or executable still fail the step.

The earlier Python runner's timing observations (eight pytest workers, batch grouping and the 2026-10 and 2026-11 baselines) described a suite that no longer exists and are not carried forward; no Rust-era whole-suite timing is recorded here, so retain exact counts, skips and exit codes from each run instead.

### Nested-sandbox portability

For final runtime verification, use the [bounded verification command groups](verification.md#running-the-suite-inside-a-runtime-sandbox), not the aggregate command. The verifier's current 20-minute per-command deadline does not cover the sum of the suite's step deadlines.

The default suite may itself run inside Cortex's runtime verification sandbox. Lifecycle verification uses a test-only launch seam, not nested bubblewrap; real subprocess outcomes, retention, cancellation and revision checks remain exercised. Production sandbox preparation remains fail-closed and has no bypass. Fixed git-context commands use a separate test-only preparation seam. Tests that execute real bubblewrap assert explicit fail-closed preparation where a user namespace cannot be created, never an inferred pass; set `CORTEX_REQUIRE_NAMESPACE_FIXTURES=1` on a host with unprivileged namespaces to run the positive journeys. See [verification](verification.md#running-the-suite-inside-a-runtime-sandbox).

### Release-grade run

For a release-grade run, verify in a throwaway clone rather than the working checkout: `git clone --no-hardlinks`, overlay the working diff, stamp there (`scripts/cortex-xtask.sh package stamp`), then run the command above. The stamp must reproduce byte-identically in the real checkout.

## Opt-in installed-binary checks (no paid call)

The Python tests that exercised a real installed Codex or OpenCode binary against a loopback fake model provider (`CORTEX_PINNED_CODEX_BINARY`, `CORTEX_PINNED_OPENCODE_BINARY`, `CORTEX_CODEX_ACP_TEST_PACKAGE`) were removed with the Python suite and have no Rust replacement; the Rust fake-engine tests and the no-paid installed gate in [verification](verification.md#installed-desktop-real-input-gate) do not qualify a real Codex or OpenCode binary. Report those checks as not run. Dated 2026-09 and 2026-10 observations of the former tests are retained in the engine pages as history only.

Two Rust tests run the installed engine bundle without a prompt, a synthetic key, a disposable engine home and the network cut off by `unshare -rn`. Both are explicitly ignored unless the bundle is named, and require `unshare`:

- `CORTEX_REAL_CODEX_BUNDLE=/usr/lib/cortex-workspace/engines timeout --kill-after=5 900 ~/.cargo/bin/cargo test --locked --offline -p workspace-service --test codex_real_chain -- --ignored` runs codex-acp and Codex App Server behind the native launcher with a fixture plugin and owner MCP server, and requires that a Cortex session starts only its relay (a control launch without the thread feature config must start the plugin's server).
- `CORTEX_REAL_CLAUDE_BUNDLE=/usr/lib/cortex-workspace/engines timeout --kill-after=5 900 ~/.cargo/bin/cargo test --locked --offline -p cortex-engine --test engine real_claude -- --ignored` starts four claude-agent-acp sessions at once, twice, and requires `session/new` and the routes' configure calls to keep the transport.

They establish start-up and configuration behaviour of those exact installed versions only, not model, tool or desktop behaviour.

## Why a default run cannot start a paid campaign

Nothing in the default suite can reach a paid engine, and this is enforced in the product, not by convention:

- The paid probes (`cortex-paseo-tools probe-codex` and `probe-claude`) refuse to do anything unless **both** `--i-authorize-paid-call` and a non-empty `--approval-ref` are supplied (they also require `--adapter` as an absolute executable path). Either flag alone exits non-zero before any engine is loaded. The default suite never passes them.
- Tests that spawn the real `cortex-acp` run against a fresh temporary `HOME`/`XDG_CONFIG_HOME`/`XDG_STATE_HOME` with no connections configured, so `session/prompt` fails closed at route resolution before any engine process could be launched, regardless of which engine binaries happen to be on `PATH`.

A live campaign therefore requires an explicit, separately authorized invocation. It cannot be reached by running the test suite.

## CI note

CI jobs should run as a non-root user so permission-denied cases are not bypassed. Current totals depend on the checkout and environment; record the exact passed, skipped and failed counts from each run rather than relying on earlier recorded counts. Remaining conditional guards are platform guards (user namespaces, POSIX FIFO support, symlink support, `tmux` presence) whose logic is also covered by unconditional tests; they are not the sole coverage of any mandatory case.

Settings-only routing and install behavior and profile deletion are covered by the `workspace-service` and `cortex-paseo-tools` suites and the Paseo `test:config`/`test:settings` scripts. No-paid tests do not establish production migration, installed desktop reachability or a paid route. Migration tests use disposable fixtures.

### Project runtime store ignore invariant

The `workspace-service` and `cortex-core` suites check Git effective ignore semantics, digest/replay/no-follow and authority protections, native result boundaries, consented deletion and command completion. These are isolated no-paid runtime tests, not Desktop or native-model evidence. See [ignore boundary limits](../features/permissions-and-containment/index.md#runtime-store-ignore-protection).

## Cortex Workspace local slice

The Workspace checks are listed with their commands in [verification](verification.md#cortex-workspace-local-slice-checks-no-paid-plus-container). The test files, grouped by area:

- Wire contract and generation: `crates/workspace-protocol/tests/contract.rs`, the Node vectors in `packages/workspace-contract/test.mjs`, and `scripts/cortex-xtask.sh generate-contract check`.
- Pins and prerequisites: `scripts/cortex-xtask.sh check-pins`.
- Adapter, identity, projections, outbox, decisions, starts and results: the `workspace-service` tests (`task_actions`, `task_facts`, `service`, `native_sessions`, `native_desktop`) and `crates/cortex-core/tests/outbox.rs`.
- Rendered layout geometry: `packages/workspace-ui/test/layout-fit.mjs` with `layout-fit.driver.mjs` (a Node driver over the C WebKitGTK window in `test/rendered/`; no Python). The Docker run, its widths and its limits are in [verification](verification.md#cortex-workspace-local-slice-checks-no-paid-plus-container). The source-level layout rules are pinned by `packages/workspace-ui/test/layout.test.tsx` and `packages/workspace-ui/test/interface-rules.test.ts`, which also forbid a stylesheet from styling by `data-why` or printing it with `content: attr()`.
- Service, journey and integration: `crates/workspace-service/tests/native_desktop.rs`, `service.rs` and `cold_start.rs`.
- Worker profiles: `crates/workspace-service/tests/worker_roles.rs` exercises canonical profiles and retained role identities through the real runtime, gateway and relay. The recording no-model peer checks base instruction delivery, the capsule, the served catalogue, read tools, write refusals and result publication. For review it covers APPROVE, REQUEST_CHANGES and BLOCK. Each check prints PASS, FAIL, GAP or NOT_RUN with its reason. FAIL fails the run.
- Channel stores: `crates/cortex-core/tests/storage_location.rs` and `store_format12.rs` (both private paths, release/dev separation and format-11 migration), plus the `workspace-service` coexistence and unowned-dev-store refusal tests.
- Python-era projects: real format-11 and format-12 samples written by the retired Python runtime (`tests/fixtures/python-era/`, provenance and SHA-256 list in its `PROVENANCE.md`) are exercised without Python or network by `crates/cortex-core/tests/migration.rs` (verified upgrade with data parity; an unsupported format-11 shape rolls back with the main database unchanged) and by the `python-era` cases of `crates/cortex-acp/tests/incoming.rs` (helpers in `tests/support/python_era.rs`, fake engines, Dev channel): format 11 and 12 opens, read-only old sessions (`legacy_session_read_only`), a new session, format-10/unknown refusals with unchanged files, wrong root (`project_storage_mismatch`) and legacy root. Run `timeout --kill-after=5 1500 ~/.cargo/bin/cargo test --locked --offline -p cortex-acp --test incoming -- python-era` under `umask 022`.
- Notifications: `crates/workspace-service/src/notifier_tests.rs` (`notifier::tests`) checks the mapping from runtime tasks, owner board and pending decisions to each kind and target (and what stays quiet), one notification per task or sprint with replacement and withdrawal, the focused place, kinds turned off and the first start, a click on a raised id with its token, the claim and the one-minute pending target, the window report's shape and the launch command; `the_service_raises_and_receives_the_click_on_a_private_bus` is ignored by default and runs with `--include-ignored` where `dbus-daemon` exists, on a private bus in a temporary folder (never the owner's session bus): a stand-in server answers `Notify`, sends `ActivationToken` and `ActionInvoked` to the sender and receives `CloseNotification`. `session_bus::tests` checks the wire layout and the parser. `packages/workspace-ui/test/notifications.test.tsx` checks the window's own question notifications; `packages/workspace-ui/test/notification-clicks.test.tsx` checks each target's place, stale-target fallbacks, the accepted click shapes, focusing a tab that already shows the place, revealing the question or result card, a window started by a click opening its target, the focus report, and the fallback to the window's own notifications when the service does not raise them. The desktop crate's `navigation::tests` and the `policy` test check the target and request shapes and the phone refusal (without the `desktop` feature); `workspace-client` bridge tests check the `notification_open` event. The desktop `notification::tests` checks the window's payload; `delivery_and_click_on_a_private_bus` is explicitly ignored unless run in a disposable container under `dbus-run-session` with `CORTEX_NOTIFICATION_TEST_BUS=private-container`.
- Packaging and channels: `crates/cortex-xtask/tests/repo.rs` (identity, runtime payload with no Python and no `src/`, 23 worker skills) and the `cortex-xtask` unit tests for the Debian version, channel overlay and installed gate. The rendered journey, its series runner and its image recipe are `cortex-xtask` commands (`check-rendered`, `journey-series`, `rendered-image`, `rendered-scrollbar`); their unit tests cover the visual judge, the series evidence rules, web-process termination accounting, the stale accessibility-node rule and the attachment stage's fixture PNG, base64 and prompt-delivery rule, and the journey itself needs Docker and a built archive directory (see `docs/project/verification.md`).
- Domain and presentation packages: `npm` test scripts in `packages/workspace-domain`, `packages/workspace-ui`, `apps/cortex-workspace-desktop` and `prototypes/cortex-workspace/desktop`.

Passing counts change with the suite and are not evidence on their own; the retained command receipts are.
