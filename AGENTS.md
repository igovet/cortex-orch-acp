# Cortex repository development

The product is Rust and contains no Python. Use the pinned Rust toolchain (`rust-toolchain.toml`) through `~/.cargo/bin/cargo` and run builds and tests under `umask 022`. Runtime behavior belongs entirely below `./`.
Do not activate orchestration merely because this repository is named Cortex;
only an explicit user selection activates the bundled orchestrator skill.

Cortex is an incoming ACP v1 stdio agent (the Rust binary `cortex-acp`,
`crates/cortex-acp`), not a plugin hosted inside another
agent's process. See `docs/project/architecture.md` for the full section map.
The Codex-plugin/gateway harness (the MITM gateway, the pinned-dependency
installer, native Codex profile registration, the lifecycle hook dispatcher, the
Codex-native `_meta` adapter, and the `.codex-plugin/` manifest) is not part of
the product. `SECURITY.md`'s "Current ACP boundary" describes the current security model.
Treat `docs/project/index.md`, `docs/features/index.md` and `SECURITY.md` as the current product references.
Documentation never references tasks, assignments or task reports.

The runtime owns the task lifecycle, dependency graph, scheduling, engine routes,
permissions, mandatory independent review, verification and completion. Fast
retains the current independent-review obligation when review is required. Models
propose plans, analyze evidence and submit reports/results. Keep tool argument
contracts in advertised schemas and property descriptions, never in skills or
profile instructions. One narrow exception: the `codex-acp` tool cheat sheet
(`compose` in `crates/workspace-service/src/native_instructions.rs`) may restate required
and optional fields, enum values, array item fields, schema-derived numeric/length
bounds and an example call, because it is rendered mechanically from the live
channel tool schemas (`schema::catalogue` in `crates/cortex-engine/src/schema.rs`) at session start and appended only to `codex-acp`
sessions, whose code mode lists nested tools by name and description only. It
is derived output, not authored prose: never hand-edit contract text into it,
and it does not reintroduce model-driven delegation. Generate only the five canonical worker
profiles. Compose worker instructions from a base and the selected competency
modules. Retained roles keep their original access classes, routing and shared
report protocol. Do not reintroduce model-driven delegation,
acceptance or compatibility routes. Model-originated mutations require dispatched,
channel-verified MCP tools/call; runtime-owned state transitions and events commit
transactionally. Release readiness is decided only by the checks listed in
`docs/project/verification.md`; do not treat a checkout as releasable without them.

Throughout design, implementation, qualification, and live work, use only
capabilities that are actually supported and observable in the currently installed
host and engine version. Before relying on a capability, verify that it exists in
that current host. Do not require hypothetical or future host APIs, typed contexts,
receipts, hooks, enforcement, models, tools, or transports. If a needed capability
is absent, redesign within current-host mechanisms or report the work genuinely
impossible; do not wait for or request a new host, synthesize evidence, claim a
host enforced a boundary it did not, or mark an attempt accepted without real
evidence. Tests and acceptance scenarios must themselves be executable today.

Tasks finish without self-made blockers. The runtime records host facts at
task start (GitHub CLI and native logins by exit code, passwordless or
password-needed sudo, free space, display, Docker, Git state) into the
coordinator's capsule; plan around them from the first turn instead of
discovering them late, and treat a gap as a fact to work around, not a stop.
Project rule files (`AGENTS.md`, `CLAUDE.md`, `CLAUDE.local.md`, `GEMINI.md`,
`.agents/`, `.claude/`, `docs/project/verification.md`) carry no default write
protection: when the work needs a rule-file change, the runtime approves it like
any other project file and the owner is not asked; only an explicit owner
`deny-write: <path>` protects one. Reuse built
packages; `build-deb` keeps only the newest two builds and caches per channel
(`scripts/cortex-xtask.sh clean-builds`), and `target/` is cleaned only with an
explicit `cargo clean`.

### Temporary files from builds and verification

The agent that starts a build, test or qualification run owns its cleanup,
including work delegated to subagents. Before creating a large worktree,
toolchain copy or compilation cache, check free space on the filesystem that
backs the scratch directory. Reuse compatible inputs and retire a superseded
run before creating its replacement.

For disposable build and verification worktrees on a configured build mount, launch the complete run through `scripts/with-build-storage.sh --worktree COMMAND [ARG ...]`. Write its report and handoff evidence under `$CORTEX_BUILD_EVIDENCE`. In an existing checkout, `scripts/with-build-storage.sh ~/.cargo/bin/cargo ...` selects the shared compiler cache. Use the normal Dev/Release package launchers for archive builds.

Give each run a private scratch directory and a separate private evidence
directory. Set up cleanup at launch for success, failure and interruption.
For detached jobs, bind cleanup to the job's lifetime. On restart, reconcile
abandoned directories against the recorded job identity. Preserve the report,
necessary diagnostic logs and any package needed for handoff or the next check.
Verify retained package hashes before releasing the scratch copy.

Once the last consumer finishes, remove that run's disposable worktrees,
extracted packages, copied tools, dependencies and build outputs, including
those under `/tmp` and `/var/tmp`. Check for remaining processes, mounts and
dependent runs before removal. Use exact owned paths and unregister temporary
Git worktrees with Git. Record the retained evidence path, reclaimed space
and any still-active directory with its cleanup owner. `clean-builds` handles
the package build tree; the launcher owns these additional directories.

## Qualification evidence discipline

Apply these rules to ACP qualification evidence:

- Never invent, synthesize, or infer a passing result from an absent signal;
  an unsupported or unobservable signal is reported as such (`not_applicable`
  or a retained diagnostic), never silently treated as success.
- A hard failure, a pending/incomplete state, or mismatched/ambiguous/
  replayed/truncated evidence blocks acceptance; it is never downgraded to a
  diagnostic to let a run pass.
- Evidence must be complete and non-truncated, and must bind to one real,
  exact, non-replayed identity (task, session, artifact, or report) — no
  opaque or duplicated binding stands in for it.
- Report unrun or unverifiable checks explicitly rather than omitting them.
- No mutation, private-target access, or destructive action is ever excused
  by "it was only a diagnostic."


Use one real `pipeline.md` per task, newest edition first with older editions
below. Other reports are immutable real Markdown files. Each logical project
and channel has one private SQLite database and published Markdown tree under
the channel's XDG state root (default release `~/.local/state/cortex/projects/`).
Linked worktrees share that store. Workspace Dev has its own state root and
never reads, imports or migrates the release store. The project-side `.cortex`
and `.cortex-dev` directories retain a location marker for their channel.
Both the newest-first catalogue and report content use bounded cursor reads.
Workers select relevant reports. See [storage and recovery](docs/project/storage.md).


When the Rust store (`crates/cortex-core`) opens a project-local format-11
database with `Store::open(.., OpenMode::Initialize)`, it automatically performs
the verified format-11 to format-12 migration under the exclusive access lock,
retains a private backup in `.migration-backups/`, and relocates eligible legacy
storage with a verified location marker. For a format-11 input,
`OpenMode::InspectImmutable` and `LiveReadOnly` leave the store untouched and
report `legacy_storage_migration_required`. Format 10 and unknown formats
remain fail-closed (`unsupported_storage`). The format upgrade runs automatically
and format backup restore remains a library operation. The owner's
`project-stores return-to-project` command returns a relocated format-12 store
to its checkout. Read-path indexes and planner statistics are in-format additions, not a
format change: every `OpenMode::Initialize` open of a format-12 store creates a
missing additive index inside its `BEGIN IMMEDIATE` install transaction and runs
SQLite's bounded `PRAGMA optimize` under the exclusive access lock; read-only and
inspection opens accept a store with or without them (see
`docs/project/storage.md#runtime-indexes-and-offloaded-worker-activity`). Initialize never opens an existing database file with a plain
descriptor (closing it would drop the process's POSIX locks and let another
process delete the live WAL/SHM); see `create_private_database` in
`crates/cortex-core/src/store/locks.rs`.

Read relevant `docs/project/` and `docs/features/` pages before nontrivial work; they define the current
product contract. Also read applicable `docs/project/` and `docs/features/`
pages as supplementary current summaries. The paths in the knowledge-harvest
skill also define output conventions for a harvested target project.
After behavior changes update README.md, SECURITY.md and affected documentation;
check links and commands against source. Keep secrets, private reports and raw
host logs out of repository documents and diagnostics. Report unrun checks.

For this release use semantic version 1.0.6. After any package payload
edit, regenerate its complete content hash with
`scripts/cortex-xtask.sh package stamp` before release-sensitive checks.
Run package, profile-generation and test checks sequentially in the same
checkout. Before handing any desktop .deb to the owner, require the exact archive to pass the installed-package real-input gate in docs/project/verification.md, sequentially on disposable virtual screens, never in the owner’s session. Use the smallest meaningful tests first. Source-only profile checks use
`scripts/cortex-xtask.sh profiles check` (it takes one positional action,
`check` or `write`; `check-generated` runs the contract, instruction and profile
checks together, and `package check` validates the stamp).

## Live and model-policy rules

Real-client qualification uses a throwaway Zed profile, isolated Zed
`HOME`/XDG directories, and a separate disposable project. Do not change the
user's stable Zed settings or session. Codex and Claude use the user's existing
production native accounts: the test Zed's Cortex agent entry overrides only
its child process's `HOME` with the real user home while the Zed process and
Cortex XDG config/state remain disposable. Do not create test engine accounts,
copy credentials, or run an isolated engine login. Check native login status
without printing credentials before relying on either engine.

Default automated verification is no-paid: targeted `cargo test` runs, the
Paseo plugin type-check and `npm --prefix integrations/paseo run test:*` scripts,
and the no-paid smoke harness. The only standing paid approval is the one
short light-model standalone Workspace Dev desktop scenario required below
(`owner-answer-2026-11-29-dev-deb`). For every other paid live check or live
Paseo run, require an explicit owner request for the current work naming the
mode and surface, and record its approval reference. Without that request,
report each applicable live check as not run with the blocker "paid live check
not requested by the owner". Approval covers only the named work, mode and
surface.

- **Paseo:** `cli` (guarded headless CLI) or `desktop` (Electron), only through
  the permanent isolated `~/.paseo-dev` daemon, separate
  `~/.config/Paseo-dev` Electron profile, a disposable project, and the Cortex
  runtime launched by that daemon from the explicit absolute checkout plugin
  path. Never use production `~/.paseo` or the production Cortex agent.
- **Standalone Cortex Workspace:** Check functional changes first in the checkout
  web loop described in [verification](docs/project/verification.md#fast-workspace-web-loop).
  As a final step, build one fresh **Dev channel** desktop archive (`cortex-workspace-dev`)
  only when the change affects packaging and package composition, the Tauri or native
  desktop shell, installation, service startup or service integration, or the
  owner asks for it. A service-internal or UI-only change does not by itself
  trigger the archive; use focused tests and the web loop for it. When triggered,
  pass the no-paid smoke and one short paid scenario on an owner-selected,
  currently supported light-tier model, and install that same archive on the
  owner's computer and leave it installed for inspection. Record the standing
  approval as `owner-answer-2026-11-29-dev-deb`; it covers one short scenario
  only, on the standalone Dev `desktop` surface. Follow the
  [desktop procedure](docs/project/verification.md#standalone-cortex-workspace-desktop):
  smoke supplies the exact-archive evidence for drive; both test by extraction
  with real HOME, keyring and existing native/gh logins, private per-run Dev
  XDG roots, private authenticated Xvfb for the required checks, and a
  disposable project. The separate host installation must not require the
  owner to type a sudo password. Never install, modify or restart the release
  package or service, touch production `~/.paseo`, or use or change the owner's
  projects, settings, registrations or stores during qualification. Observe
  the real window with XTEST input and screenshots or recordings.

On either route, preserve the production-account rules above: no copied
credentials, test accounts or engine login; check native login status without
printing credentials. Use only an explicit owner-selected engine/model route
supported by current settings and observed host data; do not substitute or
automatically escalate. Heavy models remain prohibited in routine live
qualification.

The no-paid default automated suite
(`scripts/cortex-xtask.sh test-fast`, see
`docs/project/test-matrix.md`) cannot reach a paid engine and is not a
substitute for live qualification. The only paid Paseo probes are
`scripts/cortex-paseo-tools.sh probe-codex` and `probe-claude`; both
continue to require `--i-authorize-paid-call` and `--approval-ref`; run them
only on an explicit owner request and pass a reference naming that request
(for example `owner-request-<date>-cli`). `scripts/cortex-paseo-tools.sh acp-smoke` is the no-paid
startup smoke harness (schema-validated launch/protocol surface only, not GUI
evidence).

The default runner runs its steps one at a time under GNU `timeout`
(`--kill-after=5`; 900 s for build and cargo, 600 s for npm, 180 s per Paseo
script), passes a 60-second per-test deadline to the Vitest suites, points
`HOME`/`XDG_*` at a scratch directory and runs cargo `--locked --offline`.
A missing prerequisite (cargo, npm, installed `node_modules`, GNU `timeout`)
fails explicitly with exit 2. Do not run an unbounded whole-workspace test
command. Targeted `cargo test` commands must also use GNU `timeout`; keep
package, profile and test checks sequential.


This release-verification obligation belongs to the owner of the Cortex
change. Run live workloads against a separate isolated project, never against
this checkout itself.

### Standalone desktop testing procedure

Use the [binding verification procedure](docs/project/verification.md#standalone-cortex-workspace-desktop).
Run from the checkout, as the owner. Use `outside_command` for qualification;
the persistent installation requires an authorized full-host route. Set `archive`
to the absolute path printed by the build.

```bash
# Host facts only (display, logins, sudo, Docker, free space, tools); never fails on a gap:
bash scripts/qualify-dev-deb.sh probe
# Build once; use the absolute archive path printed by the Dev builder:
(umask 022; bash scripts/build-dev-deb.sh)
# No-paid preflight on the exact archive:
bash scripts/qualify-dev-deb.sh smoke --xvfb --archive "$archive"
# After the installed-package gate passes, install on the owner host and leave installed:
# For a local helper configured to require signed Dev packages, sign that exact archive first:
# scripts/cortex-xtask.sh update-sign "$archive"
env -u SUDO_ASKPASS bash scripts/qualify-dev-deb.sh install --archive "$archive"
# One short paid light-model desktop scenario (approval: owner-answer-2026-11-29-dev-deb):
# SMOKE_DIR is the evidence directory of the successful private-Xvfb smoke of this archive.
bash scripts/qualify-dev-deb.sh drive --archive "$archive" --smoke-evidence "$SMOKE_DIR" -- /absolute/path/to/foreground-scenario-driver
# Delete named stale Dev build pairs only after all checks finish:
bash scripts/qualify-dev-deb.sh cleanup build-XXXXXXXX
# Disk hygiene (keeps the newest per channel; also automatic after every successful build):
scripts/cortex-xtask.sh clean-builds --dry-run
```

Smoke and drive extract with `dpkg-deb -x` into a private scratch directory,
run the service and desktop under private Dev roots, and remove scratch at
teardown. They do not register or test the owner-host installation. The install
command uses `sudo -n` and needs existing noninteractive authorization for the
machine's Cortex package helper or for apt. Only the separate manual
`install --askpass` mode can open a password prompt.
Use an authorized full-host route for installation; do not bypass host consent
or change sudo policy. If noninteractive authorization is unavailable, record
the failed or unrun installation rather than prompting for a password. Remove
only stale build files, not the installed Dev package.

Drive always runs on a private authenticated Xvfb (never the owner's display);
`--real-display` is for smoke only. Xvfb, xauth, mcookie, xdpyinfo, xdotool and xprop
are required, and a missing one exits 1. View PR addresses are recorded as digests in
`opener.sha256` and never handed to a browser (`--capture-opener` is accepted but
unnecessary).

The launcher verifies the exact archive (package name, manifest SHA-256,
bundled engines), extracts it without maintainer scripts and starts its service
and desktop with private Dev XDG roots and the owner's real HOME, session bus
and gh configuration. It unsets `CORTEX_ROUTING`. Smoke sends no task: it reads
back machine settings, the observed light route and the matching portable
default over the run's own socket, clicks the window and keeps a screenshot.
Before paying, the driver repeats the settings and route/default readback on
its own socket, confirms the route in the rendered app and checks native login
by exit code without printing credentials. A desktop window does not qualify
phone-width behavior; View PR needs an accepted task with a PR, Update needs
`taskWorktrees`, and older pages need a long enough conversation.

Environment problems are facts, not stops. For smoke and drive, exit 3 lists
unobserved steps; a refused noninteractive install is a separate failure.
Adapt where possible: use a private Xvfb, install what is missing,
ask the owner to sign in through the question route while other work
continues, or report the step as not run. Never present an unobserved step as
a pass. Build an archive once and reuse it (`--archive newest`); do not rebuild
packages repeatedly, and never write isolation infrastructure for a run.

## Paseo development and plugin safety

Never update, reinstall, or otherwise modify the production Paseo installation,
~/.paseo, or its cortex-acp plugin. All Paseo/plugin validation must use only the
permanent dev instance at ~/.paseo-dev, its separate Electron profile
~/.config/Paseo-dev, a distinct daemon endpoint, and a disposable project. Refresh
that dev home only with `scripts/cortex-paseo-tools.sh paseo-clone` while its dev daemon
is stopped; the production home is read-only to that utility. Before using an
isolation flag or environment variable, verify it against the installed Paseo version
and ACP bridge. Follow [the dev Paseo environment guide](docs/project/dev-environment.md).
A read-only `/opt/Paseo/resources/bin/paseo --version` check on 2026-10-14 reported
installed Paseo 0.11.2; CLI/isolation observations recorded for 0.10.x and 0.9.x are
historical and do not qualify 0.11.2.
A read-only `--version` check on 2026-10-16 reported installed Paseo 0.11.4, and its guarded CLI help matched the `run`, `send`, `wait` and `inspect` options recorded in the dated note of docs/project/dev-environment.md. This does not requalify 0.11.2 or the historical 0.10.x and 0.9.x observations.
A read-only `--version` check on 2026-10-23 reported installed Paseo 0.12.0, and the guarded wrapper's `run`, `send`, `permit`, `wait` and `inspect` help each exited 0 with the options recorded in the dated note of docs/project/dev-environment.md. An owner-requested paid `cli` qualification that day, through the isolated `~/.paseo-dev` daemon and a disposable project, passed the lifecycle/review/verification, model-remark consent and question/answer resume scenarios. This qualifies CLI runtime/protocol behavior on 0.12.0 only: rendered desktop/GUI behavior was not run, and it does not requalify the 0.11.x, 0.10.x or 0.9.x observations.
A read-only `--version` check on 2026-11-03 reported installed Paseo 0.15.0, and the guarded wrapper's `run`, `send`, `permit`, `wait` and `inspect` help each exited 0 with the options recorded in the dated note of docs/project/dev-environment.md (`send` also advertises `--behavior`, and `permit allow` supports `--input`). An owner-requested paid `cli` qualification that day, through the isolated `~/.paseo-dev` daemon and disposable projects, passed the lifecycle/review/verification, model-remark consent (on a Git-initialized fixture; an earlier non-Git fixture failure is recorded in the dated note) and question/answer resume scenarios. This qualifies CLI runtime/protocol behavior on 0.15.0 only: rendered desktop/GUI behavior was not run, and it does not requalify the 0.12.0, 0.11.x, 0.10.x or 0.9.x observations.
Recheck the installed CLI/bridge and guarded wrapper before live use. Invoke `scripts/cortex-paseo-tools.sh paseo-dev --
...`; it defaults to ~/.paseo-dev, rejects ~/.paseo, and blocks command-level endpoint
overrides. If the installed build cannot be shown to isolate every required state and
the daemon endpoint, do not launch Paseo or install the plugin; report the missing
evidence.

### Requested Paseo live modes: `cli` and `desktop`

Both modes run only on an explicit owner request naming the mode (see above).
In `cli` mode, drive a Cortex agent headlessly through the guarded wrapper
(`run`, `send`, `permit`, `wait`, `inspect`) and check outcomes against the
disposable project's channel store; it establishes runtime and protocol
behavior, not rendered GUI behavior. In `desktop` mode, use the Electron app as
described below. See the dev Paseo environment guide for the `cli` commands.

### Dev Paseo GUI verification

For a requested `desktop` check, use the persistent isolated dev home with the
Paseo Electron Desktop application. The historically inspected Paseo 0.10.0 CLI help listed CLI commands but no web-client launch
command. This does not establish whether a daemon-served UI exists. Use the
Electron app connected to the isolated dev daemon for rendered behavior unless
a supported alternative is independently verified. Until recovery is qualified for the deployed version, apply plugin updates between active tasks. A host SIGKILL without SIGTERM cannot be recorded; native engine actions have no retained command receipt. Outside a
requested `cli` check, CLI use is secondary and covers daemon health, plugin
registration and logs only.

Before testing, install plugin dev dependencies and pass type-check:

~~~bash
npm --prefix integrations/paseo ci
npm --prefix integrations/paseo run typecheck
npm --prefix integrations/paseo run test:activation
npm --prefix integrations/paseo run test:steer
~~~

Type-check failures block GUI testing. Always supply the plugin directory as a
full absolute path during testing. The plugin is edited in isolated git worktrees,
so its path changes between sessions. Resolve it from the current worktree root,
for example:

~~~bash
scripts/cortex-paseo-tools.sh paseo-dev -- start --timeout 60 --json
scripts/cortex-paseo-tools.sh paseo-dev -- plugin install "$PWD/integrations/paseo" --json
scripts/cortex-paseo-tools.sh paseo-dev gui
~~~

For Xvfb environments use:

~~~bash
scripts/cortex-paseo-tools.sh paseo-dev gui --xvfb
~~~

The `gui` helper selects ~/.paseo-dev, the separate ~/.config/Paseo-dev Electron
profile, binds remote debugging to 127.0.0.1 on a free port it selects by default
(or the explicit `--port`), and removes ELECTRON_RUN_AS_NODE before launch. A
busy explicit port fails before launch. It prints the selected DevTools URL and
private DISPLAY when using --xvfb. With `--xvfb`, it starts a private Xvfb on a free display, sets that
display only for the Electron child, and stops the Xvfb when the GUI exits; it never
inherits the user desktop display in that mode. The wrapper passes the current
worktree root to the dev daemon for the local plugin runtime. After the GUI check,
stop the dev daemon:

~~~bash
scripts/cortex-paseo-tools.sh paseo-dev -- daemon stop --timeout 15 --json
~~~

In Paseo Desktop, inspect the rendered timeline and the specific UI behavior under
test. CLI output, logs and CDP inspection alone do not establish a rendered GUI
result. Use CLI through the guarded wrapper for secondary diagnostics, with the
plugin path explicit when installing:

~~~bash
scripts/cortex-paseo-tools.sh paseo-dev -- status --json
scripts/cortex-paseo-tools.sh paseo-dev -- plugin ls --json
scripts/cortex-paseo-tools.sh paseo-dev -- logs <agent-id> --json
~~~

For retained-history checks, omit `--tail` and retain the exit status, output
byte count, structural event count, safe first/last event identities and any
explicit error. The currently installed Paseo's `logs --help` and retained-history behavior must be checked before
relying on historical 0.9.2 observations; if completeness cannot be independently
established, mark that check unverified. Do not store message bodies or raw logs in
repository documents or reports.
