<p align="center">
  <img src="./assets/logo.png" alt="Cortex logo" width="120" />
</p>

Coordinator and worker instructions, side-chat answers and short-text requests include an [editorial self-check](docs/features/unified-system-prompt/index.md#delivery-per-engine) for human-facing prose. It asks models to preserve evidence and uncertainty; delivery does not guarantee compliance and is not an acceptance gate.

Cortex adapts concurrent builds and tests to available CPU and memory. Workspace shows [resource waits](docs/features/task-lifecycle/index.md#host-memory-and-heavy-commands) and resumes queued work when there is capacity. It also shows [file and worker waits](docs/cortex-workspace/local-task-execution.md#waiting-for-files-and-other-work).

Worker briefs carry recent owner decisions across replans. Read-only verification uses a writable Cargo target, and final answers can display a translated label for a retained check.

Independent tasks can opt into [shared offline Cargo verification](docs/project/shared-verification.md) with an owner-enabled pinned local Docker image. Sharing requires identical immutable source inputs and execution settings; ordinary host commands remain independent.

<h1 align="center">Cortex</h1>
<p align="center"><strong>Multi-agent coordination for software work, as an ACP agent.</strong></p>

<p align="center">
  <img src="https://img.shields.io/badge/Cortex-1.0.6-7c3aed" alt="Cortex 1.0.6" />
  <img src="https://img.shields.io/badge/Protocol-ACP%20v1-111827" alt="Agent Client Protocol v1" />
  <img src="https://img.shields.io/badge/Storage-Markdown%20%2B%20SQLite-0f766e" alt="Markdown files and SQLite metadata" />
  <img src="https://img.shields.io/badge/Tested%20on-Ubuntu%20(Linux)-E95420" alt="Tested on Ubuntu" />
  <img src="https://img.shields.io/badge/License-MIT-green" alt="MIT License" />
</p>

<p align="center">
  <img src="./assets/paseo-logo.png" alt="Paseo logo" width="56" /><br />
  <strong>Recommended client: <a href="https://github.com/getpaseo/paseo">Paseo</a></strong>
</p>

Workspace shows the saved machine name on startup. Release and Dev each keep their own name. The [interface stays in English](docs/cortex-workspace/maintenance-and-controls.md#interface-language) regardless of the coordinator's reply language, and access-card actions wrap to fit narrow windows.

Both Workspace Debian packages include [built-in MCP tools](docs/project/packaging.md#built-in-workspace-mcp-servers): codebase-memory-mcp and Playwright with its own headless Chromium. Eligible workers get them without setup. For read-only review, Cortex prepares a private checkout index before offering code searches. Settings shows the bundled tools as locked.

In Workspace, open [Board](docs/cortex-workspace/SCREENS.md#conversation-adoption) just below Home to see work across the selected machine. Switch between Board and List, narrow the scope to one project, or filter by task title. On a phone, swipe across status columns and scroll within each column to see more cards. Select a card or row to open its task. A sprint card reflects changes to the task's coordinator model and effort instead of continuing to show the original plan's route.

In Workspace, use **⋯** on a task to open its [task actions](docs/cortex-workspace/SCREENS.md#task-actions). On desktop, right-click a sidebar row, list row, board card or dashboard task row to open the same menu.

Task conversations open at the newest messages on desktop and phone. Scroll up
to load earlier history without losing your place. Expanded command output
keeps its place while a refresh is pending.
`/skill-management` is highlighted as you type it, not linked in sent text.
Code fences and horizontal rules are visible while composing, and the message
still sends the Markdown source.
See [conversation updates](docs/cortex-workspace/local-task-execution.md#conversation-loading-and-order)
and [message shortcuts](docs/cortex-workspace/local-task-execution.md#file-mentions-commands-and-skills-in-a-message).

[Workspace keyboard shortcuts](docs/cortex-workspace/local-task-execution.md#editing-a-description-or-message) such as Ctrl+I for Inbox work when you switch to a non-Latin layout. Standard editing shortcuts use the browser or desktop WebKit's native behavior.

Workspace copies IDs, paths, Markdown messages and fenced code as plain text.
If the clipboard cannot accept the value, Workspace shows the exact text for
manual copying. Coordinators and workers can select and read [published Workspace reports](docs/features/markdown-reports/index.md#reports-from-related-workspace-items) across tasks without asking the owner to supply each ID.
Coordinators and workers can also [propose a draft change](docs/cortex-workspace/local-task-execution.md#agent-proposals-for-saved-tasks) in their current project.
Nothing is saved until you review and allow the exact proposal, even in Auto mode.

When you use **Send now** to ask for a replan while work is running, the coordinator can [stop the affected worker](docs/features/steering-and-questions/index.md#stop-a-worker-to-replan) without interrupting unrelated workers. Workspace shows the stop and its reason. Stopping does not undo changes or accept unfinished work. If the steering session waits for an engine startup slot, its reply timer starts after setup.

Use **⋯** beside a sprint in either sidebar view to close or delete it. The confirmation names the project and sprint.

On Android and narrow Workspace windows, use the menu button or [swipe right to open the sidebar](docs/cortex-workspace/local-task-execution.md#opening-the-sidebar-on-narrow-screens). Scrollable tables and panning surfaces such as the sprint graph take priority.

The Workspace sidebar shows completed sprint members out of the saved total.
[Sidebar read status](docs/cortex-workspace/local-task-execution.md#sidebar-read-status) follows the Workspace machine: opening an update on desktop clears it on a connected phone, and vice versa.
The row's tooltip and accessible name give the breakdown by status.

Workspace applies confirmed streaming conversation updates to the matching
execution as their history arrives. See [Workspace performance](docs/cortex-workspace/performance.md#board-update-latency-fake-transport-baseline).
[Older desktop tabs](docs/cortex-workspace/SCREENS.md#tabs-desktop) can release
their view without closing the tab or discarding unsent work.

Sending a message while reviewing a Workspace result returns the task to its
coordinator, including when the worktree has changed. Choose **Ask about result…**
for a read-only question bound to an eligible result version. [Questions about results](docs/cortex-workspace/local-task-execution.md#questions-about-results).

In a Workspace task, **Side chat** (or Ctrl+Shift+J) opens a floating window for your own questions about the task. It knows the task (description, state, reports, recent messages, its diff and its files through read-only tools) but never enters the task's conversation, never reaches its coordinator and never changes the task. Drag it by its header, resize it from its corner, collapse it with Esc to a pill or close it; on a phone it is a bottom sheet. It starts on the task's model and effort, and you can pick another for the chat only. Its history is kept per task in the machine's private state. See [task side chat](docs/features/side-chat/index.md).

Workspace reserves room for saving task drafts and active-task model or effort changes while a sprint is running. If a new draft is saved but joining the sprint is not confirmed, refresh the project and check for the existing draft before retrying. See [Workspace project actions](docs/features/workspaces-and-integration/index.md).

When Workspace asks you to allow Automatic to finish a sprint task, the approval names the branch it would commit to. If there is no saved target, it uses the branch checked out in the project folder. If there is no matching local branch, choose a target and check it out before approving.

In Workspace Code, the [File actions menu](docs/cortex-workspace/ide-and-git.md#code-file-actions) opens the file palette, opens the current file in an external editor, or shows it in the file manager.

In Workspace, [Archive](docs/cortex-workspace/local-task-execution.md#archive-and-service-owned-work)
can put away any retained task on a reachable machine without deleting its work.
Unfinished tasks ask first. A note shows if stopping could not be confirmed, even for a Done task.
Restore does not start or resume work.

A Workspace task waiting for another task’s files shows the holder’s board title on its card and the wait reason on its opened page.
Detailed orchestration waits, including automatic and dependency waits, are listed in the task's Work details rather than occupying the conversation header. Questions and other actions that need the owner remain visible in the conversation.

Workspace desktop shows [selective tooltips](docs/cortex-workspace/SCREENS.md#desktop-tooltip-inventory) after hover or keyboard focus. Press Esc to dismiss them.

The [Workspace conversation](docs/cortex-workspace/local-task-execution.md#conversation-loading-and-order) waits for history and decision cards to agree before showing them together in order. In Workspace, a pinned decision stays above the message box even when **Latest** appears over the conversation. If a draft becomes read-only, the composer keeps the text and displays the reason separately. Sent attachment chips tolerate the whitespace normalization used by runtime history.

In Workspace, Changes excludes target-only changes after **Update from target**, including when **Finish merge** confirms an update you committed in Git. For a stopped source merge, Cortex is involved only if you confirm **Hand to the app…**. After a merge finished in Workspace, review the diff and use **Request fresh checks** before confirming integration. For a [saved merge from an earlier version](docs/cortex-workspace/local-task-execution.md#saved-merges-from-an-earlier-version), finish or abort in Git first, then clear the saved record in Workspace; old checks do not carry over. On a separate branch, **Git → Commit…** keeps an accepted result current when the commit contains exactly the accepted files; push it before choosing **Finish → Create a pull request**. Workspace uses a configured model to draft editable commit and squash messages from bounded diffs, and Push summaries from outgoing commit messages and change counts. Manual entry remains available if drafting fails. A confirmed Push summary can prefill the PR description, not the title. See [IDE and Git](docs/cortex-workspace/ide-and-git.md).

In Workspace, **Return for rework** reopens eligible closed tasks with a new
plan and keeps earlier results in history. Old verification and owner close
decisions do not carry over. Restore archived tasks first. See
[Return for rework](docs/cortex-workspace/local-task-execution.md#return-for-rework).

In Workspace, Settings → Routing shows enabled models. Use Engines and models to enable a model before configuring it in Routing. Settings → Orchestration → **Auxiliary models** lets you choose the engine, model and effort for titles, Git drafts and worker-question translation. [Automatic](docs/configuration.md#auxiliary-models) prefers an eligible light Codex Luna route at its lowest supported effort.

In Workspace, you can add a comment to a route choice without changing the selected route. Explicit refusals still apply. See [routing and consent](docs/project/native-incoming-acp.md#native-routing-and-retained-consent).

Automatic is the default for the coordinator chat feed. You can choose English or Russian instead. The next turn uses that selection for messages, questions, clarifications and final answers. Automatic follows the original owner request, including the sprint description for tasks created from a sprint plan or revision. Everything the coordinator writes outside the feed is in English, including reports and sprint deliverables; English publication needs no approval. Workers write in English. Exact commands, paths, identifiers and quotations are preserved. When streamed coordinator prose is clearly in the wrong language, Cortex asks the same coordinator once to restate it. You see the restatement, or the original text if the correction fails, without an internal notice. Structured questions and answers are instead checked before publication.

Coordinator and worker questions mark one suggested answer without selecting it for you. Workspace shows “Recommended” (the Workspace interface is English whatever the reply language); questions the runtime itself asks with fixed answers mark the safe default the same way, and plain ACP clients see “ (Recommended)” or “ (рекомендую)” after that option’s label; you can still choose another option or write your own answer for normal questions. See [questions and answers](docs/features/steering-and-questions/index.md).

Workspace result checks list recorded skips with their reasons, including checks that required authorization and did not run. For Git projects, the read-only source check used by **Accept** uses private scratch under `TMPDIR` when set, so it does not require write access to `/tmp` itself.

For MCP result submissions, unknown fields such as `artifacts` are rejected with the offending field path. Copy `tool_call_ref` exactly from the completed command response. See [Markdown reports](docs/features/markdown-reports/index.md#result-submission-arguments).

A plan can require a particular worker to read a predecessor's immutable report
or a selected character range. The assignment brief names the exact report and
the runtime checks the worker's own page receipts before accepting its result.
Other reports are available for selective reading. [Required report inputs](docs/features/markdown-reports/index.md#required-inputs-for-an-assignment)

For materialized sprints, a coordinator receives the current task's direct
dependency context and can page through the authenticated sprint graph with
`sprint_graph`. It can read a predecessor's durable outcome and immutable
published reports with `sprint_task_result`. The runtime limits both reads to
that sprint and keeps report content bounded. Result bindings distinguish
current, historical and unbound publications. A producer must deliver each
declared output in the current revision before the runtime certifies it. File availability covers
recorded paths whose bytes can be compared with write evidence. Queue readiness
continues to follow the recorded task disposition.

In the Workspace desktop the owner can edit a created sprint after approval. The
sprint page opens on **Live sprint**, which shows every task including drafts
added later; **Edit links** on the graph (or a task's Details) adds and removes
dependencies, and **Move up** / **Move down** set priority among ready drafts.
The approved plan stays read-only. Board and List show Working before Not
started in the order the queue will use. See [live sprint graph and execution
order](docs/cortex-workspace/local-task-execution.md#live-sprint-graph-and-execution-order).

When the owner changes a running sprint task while other sprint members are
still unstarted, its coordinator checks the impact. Work can also reveal a need
for a revision. The coordinator reads the live drafts and proposes changes with
`sprint_revision_submit`. Corrections to started work use linked follow-up cards.
The independent reviewer sees the proposed artifact contracts, including changed
input providers, and the runtime checks that those contracts still match when
applying. Hybrid and Manual sprints, and revisions that affect existing
downstream executions, go to the owner for a decision. If a newer edit makes an
unapplied proposal stale, it no longer keeps otherwise eligible tasks from
starting. See [re-checking the
sprint after an owner change](docs/cortex-workspace/local-task-execution.md#re-checking-the-sprint-after-an-owner-change).

Workspace engine limits retain connected engines with an explicit Unavailable state when no provider usage is observed. Coordinator choices exclude switched-off engines. See [desktop engine controls](docs/cortex-workspace/maintenance-and-controls.md).

The incoming Rust ACP-v1 binary in `crates/cortex-acp` is the only entry for
Zed registration, the Paseo setup launch record and a Paseo source-root launch:
this checkout's `target/debug/cortex-acp`, built with
`cargo build --locked --offline -p cortex-acp -p cortex-paseo-tools`. An unbuilt
default refuses with that remedy. The Python entry and runtime were removed on
2026-11-16 (the product contains no Python); an earlier owner-requested live Paseo `cli`
qualification on Claude and Codex native accounts covered the Rust entry before
that removal, and live Zed qualification was not run. `--rust-binary` and
`CORTEX_ACP_RUST_BINARY` name another binary. The Git-install bootstrap builds and
stages the Rust binaries. Known limits remain; see
[native launch and limits](docs/project/native-incoming-acp.md#default-launch).
The Paseo shim accepts the public absolute runtime root. Native question cards and
engine permission requests keep their response correlation until an answer or
cancellation, rather than expiring after 30 seconds; disconnect clears pending waits.
Sessions accept client MCP entries no engine is handed, such as the HTTP
server Paseo injects into every session; an unconfigured stdio server still refuses.
External MCP servers can be machine-wide or per project: Settings > MCP servers with a project chosen switches machine servers on or off for it and adds servers only it has, kept in an owner-private file outside the project ([configuration](docs/configuration.md#mcp-servers-for-cortex-and-workers)).
The MCP Marketplace machine API can also add a server from the Official MCP Registry: search, card, a bounded probe that validates the tool list, then an install that records the grants the owner confirmed ([MCP Marketplace](docs/features/mcp-marketplace/index.md)). Search and card are available to paired devices; probe and install are local only. Only pinned npm and PyPI stdio packages can be installed from the Marketplace. Docker (OCI) packages have no install action; eligible alternatives on the same card remain available. This does not change manual MCP settings, host Docker or Cortex package building. Catalog npm launchers keep configuration separate from the writable package cache, so a first install can start with an empty cache. A supported repeatable directory argument (for example the Filesystem server's) requires one existing directory separate from the writable package cache and runs only in the sandbox with a read-only grant for that directory; an installed server is attached to the next session without a restart. In Cortex Workspace the same flow is Settings > MCP servers > Catalog: search, a card with reasons for unavailable items, then a probe-and-grant wizard that preserves multiline environment values without displaying them ([configuration](docs/configuration.md#mcp-marketplace)).

In the [Marketplace desktop qualification procedure](docs/project/verification.md#mcp-marketplace-qualification-matrix), smoke and drive skip Docker host checks and verify a receipt from the separate Docker-backed packaging check for the same Dev archive.
Cortex tool discovery lists only Cortex tools. For external MCP, use the exact
tool name and description advertised by the engine for the current session;
if a code index is not offered, use the available project reads instead.
For an informational request that uses a read-only MCP tool, the coordinator
records its direct answer through the normal task lifecycle. A tool result alone
does not complete the task.
Independent graph and code searches, symbol snippets and fresh path traces can overlap on a configured codebase-memory server after discovery.
[Read batches](docs/features/tool-discovery-and-read-batch/index.md) advertise each
member's exact arguments. In Workspace, a page with a continuation is shown as
more to read, separately from any failed or unrun members.
For file changes that require read coverage, use direct reads or inline batch
pages; [deferred batch reads](docs/features/tool-discovery-and-read-batch/index.md#bounds-and-delivery)
do not count toward coverage. A line longer than 2000 characters is read in
segments: continue it with the page's `next_offset` and `next_column`, and it
counts toward coverage once every segment was returned.
Question cards use Python's Paseo card shape, and the cancel Paseo sends before a
follow-up message is held for five seconds as in Python, so the message steers and
`/cortex-answer` still answers instead of pausing the task.
ACP sends the final answer before `end_turn`. After the task settles, it reads
any remaining public updates from the last sequence it sent.
The exact-hash Codex 2.3.0 and 2.6.0 installs' model catalogue is observed natively.
The binary must be built separately. Startup checks, model-efforts output, preset
and default-profile seeding, approved-adapter following and Python's request
error envelopes are available. The background engine download/registration/
catalogue pass also runs and uses verified packaged bundles; a launch the native verifier still does not admit is not observed and reports `native_catalog_unavailable`, so first-run parity is incomplete (a Codex adapter package whose `@openai/codex` dependency or vendored binary Python cannot resolve is now launched directly and observed like Python's unverified launch).
For a Rust launch the plugin's read-only store readers (worker history and results,
running commands, pipeline, project root and task binding) and its Settings reads
(user defaults, routing, profiles, MCP servers, connections and the model catalogue)
run in the Rust `cortex-paseo-tools` binary, which must sit beside `cortex-acp`
(`cargo build --locked --offline -p cortex-acp -p cortex-paseo-tools`); without it
those reads are refused, never served by Python. Its output is byte-identical to the
Python readers on fixture stores and homes, apart from two declared value-free native
messages (`cargo test --locked --offline -p cortex-paseo-tools`).
Every Settings change also runs natively there: user defaults, routing (user and
project files), routing profiles (create, save, update, delete, activate,
deactivate), MCP servers, connection rename/session limit/validate/remove, the
project ceiling and the default preset (read, apply, reset), plus catalogue refresh,
engine discovery, onboarding and pinned engine download. Each keeps the Python API's
revision checks, owner lock, atomic file bytes/modes and refusal payloads (`field`,
per-item `errors`, `current_revision`), checked against Python on fixture homes.
Plugin automatic setup runs `cortex-paseo-tools setup`, cortex-acp's native first-run
pass. Build both binaries for the same channel: Settings, setup and the agent share
compiled-channel roots. Dev uses `cortex-workspace-dev` beneath the launch XDG config
root and `cortex-workspace-dev/state` beneath its XDG state root, plus `.cortex-dev`
for project settings; release keeps the ordinary roots and `.cortex`. A runtime
`CORTEX_WORKSPACE_CHANNEL` value cannot switch these native Settings roots. Only shapes the Python provider alone can answer refuse explicitly with
`config_api_unavailable` and their reason before any effect: an OS-keyring connection
validation, an installed or named OpenCode binary (its version probe needs the
OpenCode namespace jail), a catalogue refresh whose engine has no qualified native
producer, and settings numbers outside the exact native range. See
[Settings under the Rust launch](docs/project/native-incoming-acp.md#paseo-settings-under-the-rust-launch).
Cached first-run catalogue entries must pass evidence and route-identity validation;
new observations publish under the registry lock after rechecking the connection.
Startup repairs an existing public configuration root to 0700 and updates the connection registry under the owner lock. A pre-task model or effort choice is saved as the user-default route; a
model change drops the previous model's effort before the new model is checked,
while re-sending the current model keeps it, like Python. The provider, model and
thought-level options now match Python's picker: Zed gets per-account providers
(labelled with the signed-in account when it can be read) and provider-scoped
models, Paseo gets one model picker with exact route IDs across accounts, and
the thought level shows its observed default. Each new session also refreshes
the catalogue once per connection without a prompt, like Python. Every Python
`/cortex-*`, `/harvest`, `/harvest-refresh` and `/skill-management` command is
advertised and replies with Python's text, usage errors and transcript;
`/cortex-clear` previews retention but refuses a confirmed deletion (Cortex Workspace separately archives and, by default, purges closed old tasks automatically; see [configuration](docs/configuration.md#workspace-storage-retention)), and other
`/cortex-*` text that Python does not recognize is an ordinary prompt.
`/cortex-new-task` retains the invoking client's access mode and language; cancelling
that prompt stops only its separate task, not the invoking session's existing task.
A missing route, image-capture refusals and refused-prompt transcript rows now match Python's
error envelopes. Image, embedded-resource and link attachments of a follow-up prompt
to an admitted native task are retained as its next source revision, listed under
that prompt's transcript row and sent with later engine prompts; one task's retained
attachments stay within 10 MiB in total. Internal control retries with the same request
identity and capture return the settled receipt without duplicating input; changed
captures conflict and unfinished controls remain unknown. While a turn runs, a typed message answers
its one open worker question (a number selects that option), `/cortex-answer <n>`
picks among several, and with Paseo's question cards a typed message also answers
the coordinator's open card, as in Python. Python-created
sessions reload with Python's options, read-only. Claude account-label lookup
shares one five-second deadline across execution, pipe reading and cleanup;
timeouts fall back to the engine name, including when a descendant retains stdout.
It uses the same native service host and refuses an already-owned project rather
than starting a competing scheduler. It is not the installed ACP entry point:
initial image/resource snapshots, worker question batches and read-only legacy
history loading and owner-configured stdio MCP worker attachment are supported.
External tool grants are filtered per role; consultants receive none. External
servers run under Landlock (real filesystem readable except secrets and Cortex
stores, writes only to their grants, shared network) unless the owner explicitly sets
`"containment": "none"` per server or as the registry default, which runs them
with the owner's full user authority (see [configuration](docs/configuration.md)
and [SECURITY.md](SECURITY.md)). Native
routing now exposes owner-configured menus, plan hints, effort policy and
recorded-consent selection. Rust table tests cover the legacy English/Russian
request, chosen-option, project-instruction and explicit-effort cases; plan
previews retain instruction provenance and explain preferred or hot hints.
Coordinator questions now retain evidence-backed skill proposals and route exact
approval to the skill-management planning request; declined or unclear answers
never change project files. Channel-scoped native draft/publication/report reads and
bounded schema discovery are available; published results must name the calling
principal's own evidence. Native model, effort and language slash commands reuse
the validated selectors. Access controls now persist Development/Guarded/Auto,
confirm observed worker engine modes and govern one-shot outside-write/command
routes. Workspace-service recovery now adopts Python-owned format-12 tasks under
its scheduler fence, advances their owner epoch and preserves unknown-effect
barriers. Settled checkpoints and pending questions continue natively; old sessions
and in-flight effects are never replayed. Native history reload does not dispatch
tasks; explicit follow-up input
resumes a paused task, and new-session startup can recover a settled coordinator
from retained state. Observed compaction and settled coordinator replacement
rebuild bounded capsules from recorded constraints, answers, sources and current
work; instructions and served schemas are redelivered. Post-verification
reconciliation supports synthesis, owner questions, certified answers,
verification repair and budgeted replan/scope/escalation proposals. Rejected
synthesis disclosures now identify the current unresolved check names and explain
how to correct the proposal; old revision names cannot silently close new gaps.
Permission approval is not synthesis acceptance. A task completes only when its
final result reports every goal outcome of the plan done; an approved stage that
misses the goal returns to planning without verification, and an INCOMPLETE review
reaches verification only on the owner's close-as-is decision. Native source,
project-file and Git tools now retain channel-local read coverage and full command
output. Auto runs every command directly on the full host as the owner with no owner
card: deletions, administrative commands and the live store files included. In Guarded and Development,
for read-only roles and for runtime verification, brokered worker commands run on
the host at their real paths, with the owner's tools, PATH, HOME and network,
under a Landlock ruleset: writes only to the writer's checkout, a private scratch
(TMPDIR) and the owner's tool caches (Development also `/tmp` and `/var/tmp`),
and no reads of recognised owner keys and credential stores, the project's `.env`
files or the live Cortex stores outside a writer's checkout; ordinary files
readable by the owner remain readable to verification, including when the
project root is the owner's `HOME`; no namespace, mount
or snapshot copy, and no bubblewrap. Writing roles receive project-wide command
grants independently of reservations; Development permits outside cwd.

When two workers need the same file, a file wait can identify the holding
step. Workers can exchange a structured question and reply about the file’s
interface or when to recheck the reservation.
[Shared file reservations](docs/features/orchestration/index.md)
Verification can write existing Git-ignored directories; other project writes
are refused. Review baselines record the current Git
commit when one exists. Ignored build outputs have a separate metadata check;
if it cannot finish, review still runs and can use a complete list of changed
project files. Whole-project writers can update Git data
while configuration/hooks/pointers stay guarded. Guarded HOME tool state,
read-only relocated caches, SSH config/opt-in askpass, hardlink detachment and
expanded owner denials use the Rust command backend. Main source/text reads
are not subject to the image-size cap; oversized catalogues/schemas retain whole
JSON for paging. Answer reads preserve recorded transport-session provenance,
and retained output can follow the same owner scope across channel replacement.
Native file replacements require complete, non-truncated same-channel read
coverage of the current digest; a partial read hash is identity, not overwrite
authority. Missing, incomplete and stale read errors provide correction guidance,
not access decisions. New files use the absent-content precondition.
File replacements now retain before/after hashes and reconcile matching on-disk
bytes after restart without replaying an edit. Unmatched or legacy intents remain
unknown. Brokered commands now run under independent Rust supervisors with
boot/PID/start identities and private output/status files. Service shutdown
joins driver jobs and releases background merge refreshes and exit rechecks
waiting for the owner-control lock.
After a service restart,
the same command can be observed or owner-stopped without relaunch; lost or
mismatched supervisors stay unknown until their process is provably gone, when the
receipt is settled with an unknown outcome (a launch whose payload was never released
settles as not started), so no lost call blocks close or repair. A lost worker is retried
only when its receipts are complete or settled with an observed end (an owner stop, a final
supervisor status, a launch that never started); one settled with an unknown outcome still
goes to the coordinator or owner. A command start of an earlier host left without its exit
event is settled from its own receipt or a later event of another boot, so it no longer holds
its task on every restart. Recovered output and exit status never
invent a project-revision binding or certify a passed check.
Worker results derive evidence strength and check retained output, project-digest
or work-set bindings (a `command_run` pass whose own scope and written files were
unchanged across the run and at submission verifies even when another task changed
other files of the shared checkout), duplicate references and trivial commands,
including confirmed outside-command receipts. If the checkout observation
is incomplete, every claimed pass needs independent work-set evidence. A plan can declare an observation or
test-only node read-only. Its scope names the inputs of its checks, and the node can
run alongside checkout writers without a write reservation. Plan acceptance reports
current write-lease contention and overlapping scopes of independent writers.
Failed check history now derives exact
latest-rerun closures, explicit probe retractions and supported invocation
corrections; unknown or trivial passed claims stay unverified, and an open failed
check is refused naming the check, its receipt and the gap that keeps it open.
Inline shell scripts verify only as `umask`/`export`/`cd`/`set` setup followed by
one simple check command; other inline-shell status-flow analysis remains
unfinished.
For supported sessions, known limits and qualification, see [native incoming ACP](docs/project/native-incoming-acp.md#known-limits). The Rust [Core store](docs/project/storage.md) owns format-12 storage, file-backed reports, newest-first pipeline editions and bounded readers. The runtime publishes each generated pipeline edition directly through a crash-recoverable file intent.
The [recovery capsule](docs/features/recovery-capsules/index.md#native-retained-state-capsule-current-rust-runtime) reads unresolved command starts from a derived list and marks its omitted command count as a lower bound after 1,024 events.

An additive [configuration observation library](docs/project/native-config-read.md)
now normalizes profiles/connections and reads credential-redacted connection
management metadata with exact byte revisions and MCP management with env presence
only, ordered entries and per-entry validation problems. Malformed MCP documents
retain their safe surface error without erasing other settings. Its composed reader feeds advisory
Claude caches, bounded Codex rollout observations and exact-model context into
the settings envelope without writes or engine probes. An additional composed path
loads the full routing management view: project/environment/user precedence,
byte revisions, normalized rules, builtin metadata and cached observed efforts.
Invalid earlier files never inherit lower-precedence rules. Native defaults/profile
management now adds byte revisions, stored ceilings, cached exact coordinator binding,
profile snapshots, differences and interrupted/unavailable states to that compositor.
The catalog-composed path now loads genuine cached snapshots, selector identities,
model presentation and exact settings-only eligibility/policy diagnostics natively.
It uses stored connection states and refuses unsafe/ambiguous catalogs as a whole;
display selectability never authorizes execution. Machine `config.read` now uses
the native passive reader on the bounded inspection lane, without a Python fallback.
Its result adds sanitized `diagnostics`; opening settings never refreshes accounts,
catalogs or usage. `config.action` now runs connection rename, session-limit edits
and confirmed default-preset reset in Rust, preserving complete replies, private
configuration files and revision checks. Reset retains byte-identical backups and
in-process rollback; a hard kill can still leave the two files mixed. Profile read,
create, save, rename/description update, delete and deactivate now also run in Rust,
with shared-lock revision checks, private format-1 migration backups and verified
migration/deletion rollback. Qualified format-1 and format-2 activation now uses a
native pending journal across routing, defaults/ceiling, MCP usage policy and
connection limits. Wider ignored profile-document metadata also stays native; wider
modeled fields/backing files and unqualified materialization shapes can be refused. Profiles never
capture MCP commands, arguments or environment.
Filesystem-reference validation and connection removal also run in Rust, with
complete offline reply/file/mode comparisons. Removal unlinks only canonical,
owned, regular single-link secret files without reading their contents; native
directories and keyring entries are untouched. Preset apply now seeds absent files
and the default profile natively for qualified public-payload/current-file shapes.
The bundled preset uses Claude Opus as coordinator. Automatic worker model
selection starts from the role and task complexity; see [routing defaults](docs/configuration.md#fresh-install-owner-default-snapshot).
Unsupported settings shapes fail before effects. See the [action boundary](docs/configuration.md#native-machine-actions) and [current OpenCode launch boundaries](docs/features/opencode-engine/index.md#current-rust-launch-boundaries).
`config.save` now uses the native writer for routing, defaults and MCP. Engine limits refresh in the
background with free, model-less reads (Claude Code `/usage`, Codex `account/rateLimits/read`, its App
Server without plugins or marketplace sync); see
[token and plan usage](docs/features/token-and-plan-usage/index.md#claude-plan-usage-the-local-usage-cli).
Cortex-launched Codex sessions start none of the owner's own Codex MCP servers: their relays reach App
Server as launcher config layers, not ACP `mcpServers`, and codex-acp gets the launcher's disabled
features in `CODEX_CONFIG`, so a session thread does not turn the owner's plugins and their MCP servers
back on ([Codex engine](docs/features/codex-engine/index.md)); the catalogue observation does not set it
yet. A Claude or Codex session whose transport is lost while it is configured starts once more, and every
session start failure keeps the engine's exit status, transport close reason and a private, redacted
stderr tail ([session start failures](docs/features/recovery-and-replacement/index.md#native-session-start-failures)).
A model list whose first refresh failed is fetched again within seconds and appears in the open app. The
host-only
dispatch separates display from explicit filesystem refresh; selected keyrings
refuse atomically, while stored keyring
state is displayed with a not-observed diagnostic. No keyring backend is invoked. Native prompt-free adapter/setup discovery
now composes bundle/owned-package selection, login-marker metadata, opt-outs and
passive setup status. No engine runs; unprobed OpenCode discovery stays explicitly
unavailable with a diagnostic rather than inventing installation/version evidence.
A further composed reader now loads Workspace-only mode/checkout defaults from an explicit host-selected
channel root, without creating state or using supplied Workspace observations.
A separate host-only Rust refresh helper now arbitrates selected filesystem-backed
connection states under the shared registry lock and exact read revision. It does
not run from display reads or approve fingerprints; keyring refresh is unsupported.
Desktop task pages, task detail/state and filtered conversation reads now use a
service-hosted, read-only Rust Core provider when `native.query` is advertised.
Versioned task deltas update the existing UI without refetching the project task
list. Creating a draft, with or without attachments, writes directly through the
service's reusable Rust Core writer, with the existing wire-1 request/receipt
contract. Draft files are validated against the wire limits when saved. Writable project activation uses a cooperative project/channel lease.
Confirmed draft renames retain their committed task version, so Start does not
wait for a background board refresh or reuse an older version. A task's title
stays renamable after Start (it is presentation only); its saved request and
settings do not.
A separate native session-host API now composes Rust ACP sessions with durable
channel authentication, capacity reservations and a restricted MCP gateway.
A worker whose engine connection is full waits (`waiting_for_engine_capacity`) and
starts in claim order when a slot release is confirmed; a typed provider
rate/quota refusal before any work holds only that route
(`waiting_for_provider_capacity`) and retries it after the reset. Neither fails
the worker or substitutes a model; top-level Start still refuses beyond 32 jobs.
Workers can publish inline reports and record attempt-bound native results;
publication retries reuse the same immutable report. The runtime chooses each
report's template by role and stage, hands the worker its skeleton with the
acceptance commands, owner constraints and predecessor report ids, and checks only
that the required sections are present (see
[Markdown reports](docs/features/markdown-reports/index.md#report-structure)). The native gateway accepts
validated plans. A host-owned driver claims execution nodes, schedules independent
review after observed changes, consumes fix/replan verdicts, executes bounded
read-only verification argv and checks completion invariants. An accepted worker
result revokes its channel while the host waits briefly for the pending turn's
final reply. Missing replies leave write attribution incomplete. Disposable fake-engine
tests cover that journey, a pending-review reopen, failed checks and truncated output.
Native broker sockets use a pinned parent-directory descriptor so long project or
temporary paths do not prevent session startup. Unavailable verifier containment
is an explicit refusal, never an unsandboxed retry.
Service shutdown joins its supervision and event tasks before the server returns;
their ownership cannot outlive that boundary and retain the service endpoint lock.
Worker passed-check claims still require unfinished command-tool parity.
The service now composes native Start through its ordinary desktop command handler
with a read-only configured route provider in the production service binary.
Native restart recovery now continues fully settled durable checkpoints. Unknown
session, control or verification effects are reported without replay; paused
tasks and question/wait records are preserved. Lost-session questions cannot
continue on a replacement session. Full permissions, instruction-delivery
qualification and live ACP session reattachment remain incomplete.
For defect repairs, the coordinator and workers trace an observed failure to its cause and verify the repair through the affected entry points.

Native sessions embed five worker profiles. Fresh plans choose investigation or
implementation and explicitly select relevant competencies or explain why the
base profile suffices. The runtime adds independent
review and owns verification and consultation. Retained assignments keep their
original role identity, and new automatic worker routes start from the work
complexity. Sessions inline required skills and serve role-scoped skill and
reference reads. See [adaptive worker profiles](docs/project/adaptive-profiles.md).
Native skill responses retain content-digest receipts for the exact attempt,
including completed reads of deferred skill output.
Codex receives a supplement derived only from that channel's served tool
schemas. A trusted native binding connects a saved draft to its existing runtime
task/epoch and a separate display session. Native public messages and minimal tool
activity then feed the existing history/outbox/delta path; thoughts and raw tool
inputs/outputs are excluded. See the qualified native Start boundary below.
The additive Rust `native_routes` candidate binder reads existing owner routing,
defaults, approved connection argv and genuine cached catalog identities without
Python, discovery or file writes. It handles exact coordinator defaults and a
restricted explicit-pin subset. Its configured provider checks executable availability
without launching an engine, including approved bare commands on absolute PATH entries.
Automatic ranking, live account/quota checks and project/task ceilings remain incomplete;
unsupported selection returns an explicit reason before Start admission.
The Workspace new-task chooser reflects the selected project's routing and
allowed-route list. Manual planning and recovery preserve the task's coordinator
choice rather than requiring the machine default to remain available.
Regenerate/check its instruction data with
`scripts/cortex-xtask.sh generate-instructions write` / `check` after changing
canonical profiles or skills.
It must not run beside the retained scheduler. Updated native and legacy production
hosts share a separate process-lifetime scheduler lock; conflicting owners refuse
instead of adopting unfinished tasks. Older installed runtimes do not honor this
new fence. The retained facade serializes first-use construction and keeps the
lease during ambiguous teardown.

Qualified native Start owns admission and a service-resident progress pump: draft,
runtime task/epoch, display execution, saved-input event and request receipt commit
together before engine effects. Fake-engine command-path tests exercise plan,
worker, independent review, bounded host verification, completion and versioned
UI deltas with no Python controller. Exact Start retries never redispatch.
A Send now steer is handled by the coordinator at once while workers run: it can
reply, amend just the affected unclaimed plan steps, or instruct one live
worker while the others continue. Unmentioned work and checks stay in place.
For desktop package work, the coordinator records the first release verification
level during planning and asks only when the level is unclear. Live delivery needs a saved nonblank reply and a normal
turn end; unconfirmed input stays pending for the safe boundary rather than
being sent again to another live turn (see [steering](docs/features/steering-and-questions/index.md)).
Sprint draft creation and active-task model or effort changes share eight
reserved writer slots. Settings also use a separate per-project lane. If the
writer reserve is full, the service returns `owner_queue_busy` without enqueueing
the write (see [storage](docs/project/storage.md)).
For temporary logs in Workspace Auto, write under `"$CORTEX_COMMAND_TMPDIR"` and let the runtime clean the directory when the command ends.

Workspace sessions with an advertised `outside_command` can request an in-scope host operation from a linked checkout. Repair reviews list verification commands still owed from earlier attempts.

Commands default to 1800 seconds (`outside_command` 600), overridable per call.
The production service now binds the configured native route provider by default.
Eligible legacy executions are adopted under the [native recovery fences](docs/cortex-workspace/local-task-execution.md#legacy-task-adoption). Older incoming ACP chats remain read-only.
Missing, untrusted, ambiguous or unsupported routes fail visibly without a Python
mutation fallback. A built-binary socket test covers native create/start through
completion with PATH fake engines and private HOME/XDG state; it does not qualify
real engine accounts or a released application. In Workspace, choose **Separate worktree** to start from committed HEAD in a dedicated checkout. Execution, review, verification, Changes, Code and Git use that checkout; the terminal still opens in the registered project folder. Without Git the choice is disabled. If a saved worktree task cannot start because Git or a first commit is missing, the service explains how to proceed instead of falling back to the project folder. See [separate worktrees](docs/cortex-workspace/local-task-execution.md#separate-worktrees). Owner attachments (new task, follow-up and Request-changes messages, and question answers) are retained as private source bodies and delivered to the engine; the native service advertises `attachments: true` in its capabilities, and worker guidance carries no files.

The Workspace reasoning-effort picker offers only concrete levels for the
selected model. With no choice, it uses the effort in Settings or Medium,
whichever is applicable, adjusted to the closest level the model supports.
The routing profile lists the coordinator's models apart from the worker
tiers (`coordinator_models`, Settings › Orchestration › **Coordinator
models**): each listed model coordinates in the categories you tick (Frontier,
Deep, Standard, Light), each with its own effort range. Only those models can
coordinate, the coordinator's effort stays inside the union of its model's
ranges, and tasks created from a sprint plan without an owner-chosen model get
a runtime-picked listed model from the plan item's complexity, that
category's range and provider usage. A known reading below 95% ranks ahead of
unknown usage, followed by usable routes at or above 95%. When there is no
usable category route, the default coordinator uses the sprint's access mode
and language. A profile without the list keeps the
older rule (any model with a worker tier, at its tier ranges). See [coordinator models](docs/features/routing-and-fallback/index.md#coordinator-models-and-per-tier-effort-ranges)
and [sprint task routes](docs/features/routing-and-fallback/index.md#sprint-task-routes).

The runtime normally continues work on its own. A separate senior consultation
addresses a concrete decision that available evidence cannot resolve. Planning
depth alone leaves scheduling unchanged, and replanning carries forward
relevant advice. Work failures use a strategy
ladder (repair, escalated routes, the senior consultant, another role and
coordinator model); infrastructure interruptions keep the current approach.
If a coordinator's reply is lost after it saved the final synthesis, the runtime
continues from that saved result without replaying the turn.
An already-running coordinator that reaches a sixth series of identical
interruptions without progress instead waits for the owner and shows the
recorded reason. The wait survives restart. Unknown effects are re-verified,
never replayed. A review that cannot read an item with its tools records it as
an unverified limit, and an unusable route waits for the runtime's recheck
(see [no-stop policy](docs/features/task-lifecycle/index.md#no-stop-policy-and-the-strategy-ladder)).
Missing access can pause the affected work, but the owner can dismiss the action
even for a registry or other named host without a built-in sign-in. A failing
project test that prints an authentication error does not create an access action
on that evidence alone.

Native-owned task controls now use the same Rust host through the ordinary
service handlers: send/steer, Stop/Pause/Resume, question answers, explicit Retry
and confirmed Mark resolved/Close as is. Stop settles the owned process before
replying; Resume continues the retained task (questions and worker waits stay answerable), while retry, and a message to a task that waits for the owner, is held or was reopened, use a fresh coordinator and plan; neither revives a revoked
channel. A worker turn still running 10 seconds after the runtime revoked its channel is cancelled with `session/cancel` and, without a reply within 25 seconds, terminated, so recovery never waits for that engine to finish on its own
(see [recovery cancels only live assignments](docs/features/failures-and-cancellation/index.md#recovery-cancels-only-live-assignments)). A coordinator or worker turn that echoes its own prompt, loops on the same text, writes one message of 16,000 characters without acting, or refuses is cancelled the same way, recorded as `NATIVE_TURN_DEGENERATE` (rule and size, never the text) and retried once in a fresh session; a second one moves the coordinator to another qualified model (a worker to another model or engine) and the task continues, never stops
(see [degenerate model turns](docs/features/failures-and-cancellation/index.md#degenerate-model-turns)). A message to a working task interrupts nothing: workers, review and verification continue, and the coordinator receives it once at its next boundary; an explicit `deny-write: <path>` in it takes effect at once
(see [steering](docs/features/steering-and-questions/index.md)). Answers continue the same waiting worker session. Exact request retries
return receipts without replaying effects; incomplete intents remain unknown.
Owner resolution closes unfinished work without certifying it. Versioned deltas
carry those changes; legacy-owned tasks keep their retained controls.
When you correct a running task, its Codex coordinator can send the correction
to the assigned worker while its own shell access stays read-only.
Native worker guidance reaches the same session after a confirmed prompt
cancellation; worker stop cancels only the bound assignment and settles its owned process,
leaving independent siblings runnable and an owner wait when no work can continue. Exact host-verifier commands can be stopped and retained checks rerun
in the same read-only sandbox. Native task settings persist for next use: eligible
coordinator model/effort and response language, with Guarded access only. The
effective response language also selects runtime-authored questions and
result headings. Automatic follows the original request; it does not translate
quotes or change the Workspace interface language. Native worker/check/settings
presentation reads use the same Rust store. These five
command-handler effects have disposable fake-engine tests and versioned UI deltas,
not installed-GUI or real-account qualification. Restart recovery remains separate.
See [architecture](docs/project/architecture.md#rust-core-migration) and
[storage](docs/project/storage.md#rust-core-storage-domain).

An access request waiting on another worker's declared files keeps its `retry_at`
in the runtime store. The live worker session rechecks the conflict at the
persisted 1-, 2- and 4-second deadlines and receives an automatic grant or denial
in that same session. These retries never create an owner question or expand
authority, and a non-conflict denial remains immediate. A worker holding files needed by an earlier queued request can finish its work when all the files it now requests are available.

Cortex is an incoming [ACP](https://agentclientprotocol.com) agent: a client
such as Paseo talks to it over stdio, and Cortex acts as a coordinator. It
plans your request, has its runtime dispatch independent specialist AI
workers — on different engines and models — to carry the plan out, sends
every change through a reviewer who did not write it, verifies the result
against your project's own checks, and keeps a durable, recoverable record
next to your project.

Cortex answers bounded informational requests directly and adapts the depth of
planned work and independent review to the scope, complexity and observed change
risk. Every changed result goes through independent review and runtime
verification. See [adaptive orchestration](docs/features/orchestration/index.md#adaptive-orchestration).

When a worker releases its slot, Cortex can start a newly ready step while
other workers continue. A writing worker that reports a verified failing test
gets a chance to repair it in the same session. Failed checks carry into repair
planning. Cortex checks the exact rerun evidence before completing the task
and retains the original failure in its history. See the
[repair and verification rules](docs/features/orchestration/index.md#execution-failure-repair).

Paseo history restoration validates message identity and replay completeness;
the 0.14.0 SDK's derived message and reasoning IDs are supported by the replay gate. See
[history recovery](integrations/paseo/HISTORY.md) for verification limits.

For a faster checkout functional check without a Debian build, use the [isolated Workspace web loop](docs/project/verification.md#fast-workspace-web-loop). It is not native desktop or installed-package qualification.

For local desktop Debian builds, run `./scripts/build-dev-deb.sh` or
`./scripts/build-prod-deb.sh`; archives stay under git-ignored `.workspace-build/`.
Run the prod wrapper explicitly for a non-official production-channel build in a disposable environment; its Debian version ends in `.local` and is rejected by the GitHub publisher. Dev remains the default, with a separate store.
To smoke-test a Dev archive in your real environment (real HOME, keyring and logins, private Dev XDG roots, a private Xvfb or your display), run `bash scripts/qualify-dev-deb.sh smoke --archive newest` (or `smoke` to build one first). Smoke sends no task: it reads settings, the observed light route and its matching coordinator default over the private socket, and records the GitHub CLI login exit code for the active github.com account as a fact. For an explicitly approved desktop scenario, first run `bash scripts/qualify-dev-deb.sh smoke --xvfb --archive newest`. Set `SMOKE_DIR` to the evidence directory printed by that successful smoke, then run `bash scripts/qualify-dev-deb.sh drive --archive newest --smoke-evidence "$SMOKE_DIR" -- /absolute/path/to/foreground-scenario-driver`. Drive requires the same archive digest and a private authenticated Xvfb. Drive records the same scoped fact; neither action invokes the broad host probe. Smoke and drive require a complete Landlock verifier receipt from the running candidate service and a native View PR capture probe before desktop input. The extracted desktop records View PR addresses as SHA-256 digests; it does not open the browser for these actions. Missing displays, tools or logins are not passes; drive does not start its scenario while prerequisites are unobserved. `bash scripts/qualify-dev-deb.sh probe` prints the host facts only. See the [desktop procedure](docs/project/verification.md#standalone-cortex-workspace-desktop). Every successful package build keeps only the newest two builds and caches per channel; `scripts/cortex-xtask.sh clean-builds --dry-run` previews the same cleanup ([build hygiene](docs/project/packaging.md#build-output-hygiene)).
Workspace can also be reached from an Android phone. Remote access is off by default; when the owner turns
it on in Settings, Remote access, the desktop service pairs a phone with a single-use link (QR code, 5
minutes, explicit Allow on the computer) and then serves it only through a closed allowlist of requests.
The Android app (`apps/cortex-workspace-android`) is the same interface in a phone shell: it has no local
machine, shows Code read-only and has no terminal. Its startup logo stays centered while the phone reads its saved machines and connects to the selected workspace. `./scripts/build-local.sh [desktop|apk|all]` builds the
desktop package and the APK (`scripts/build-android-apk.sh`, which needs the Android SDK, an NDK and JDK
17); a self-hosted relay stack is in `deploy/relay/`. This is built and checked by no-paid automated tests
only: nothing is verified on a physical Android device, through a relay or with a real phone paired to a
real desktop, and no Android Keystore key wrapping or app lock exist. The phone raises its own notifications
for questions, results and failures of every paired machine (no push service: while **Phone notifications** is
on in the phone's Settings, a foreground service with one quiet notification keeps the connections open, and a
tap opens the task); background, Doze and tap behaviour on a real phone are not verified. See
[remote access](docs/cortex-workspace/remote-access.md) and its
[security](docs/cortex-workspace/security.md#remote-access-built-not-qualified).

See [local build instructions](docs/project/packaging.md#local-desktop-debian-builds). An installed interaction pass does not qualify an archive that emits a native crash or allocator diagnostic; the installed gate must remain fail-closed. The Linux task window leaves GPU compositing available. Approved closure waits for outstanding service replies, then terminates only its WebKit web process through the public API before destroying the view, avoiding its EGL/Skia exit race without disabling compositing. Failed closure leaves a visible reason; the independent service stays alive. Disposable software-display checks are not real-GPU performance qualification.

Workspace's Rust service starts without an interpreter or Python helper assets, and the `.deb` depends on no `python3` and ships no `src/` or `.py` files. Native Git/files, task/history reads, Settings and native-account setup stay available; requests that only the former Python helper could answer are refused natively. Bundled engine/voice assets use the trusted runtime root. See [native service startup](docs/cortex-workspace/local-task-execution.md#python-independent-native-service-startup).

Workspace Fetch, Pull and Push use the owner’s existing Git credentials and session SSH agent without asking for credentials in the terminal. See [Git authentication](docs/cortex-workspace/local-task-execution.md#git-authentication). Workspace also fetches the open project's upstream in the background so incoming commits show without pressing Fetch, Pull is merge-only, and a Pull that stops at a conflict can start a task to resolve it (a checkbox in the Pull confirmation, on by default, or the **Resolve conflicts with the configured model** button); see [Git actions](docs/cortex-workspace/local-task-execution.md#git-actions-and-the-project-pull-handoff). Pasting more than 4,000 characters into a message or task field attaches it as a text file instead of filling the field.

Workspace waits for its local service socket on cold start, separately from request deadlines. Reconnect
invalidates presentation caches without waiting for each project controller. Registered projects remain
listed while their stores load or fail; those issues stay on the affected project. Slow reads finish in
the background with no read deadline on the service or the client (a slow read keeps its skeleton or the
confirmed saved view, never an error; only a disconnect, refusal or unreadable store fails it), and failed
reads retry without replaying actions; a failed repository read retries on its
own within seconds and names an owner-fixable cause such as an unsafe private settings folder. A normal
pending read is silent; only repeated failures produce a project issue. The desktop renders its last
confirmed, display-only board snapshot before service readiness, then reconciles it. Native batched task
reads and saved sprint membership no longer wait for full conversation/worker history. Queue state is
never inferred from UI loading. Sprint membership remains behind a successful complete first board even if
that read rejects; facts reads request a coherent reread for new members instead of publishing unloaded
IDs. A window reads only what a screen on view shows, never on a blind timer for what is not on screen
(see [reads follow what is on screen](docs/cortex-workspace/consistency-and-recovery.md#reads-follow-what-is-on-screen)).
Starting without a failure reason is silent, including on the sprint summary. The first screen waits only
for the machine's settings (`config.read` and project overrides), never for the machine overview with its
storage accounting:
that is read when a screen that shows it opens (see [startup](docs/cortex-workspace/SCREENS.md)). See [connection and project recovery](docs/cortex-workspace/consistency-and-recovery.md#startup-and-project-read-isolation). The [installed dev gate](docs/project/verification.md#installed-desktop-real-input-gate) exercises fresh-profile launch, an observed ten-second service-start delay and three visible registered projects (one unreadable store), including registry preservation across plain apt upgrade. Release-channel upgrade remains outside that harness.

Workspace distinguishes a recorded interrupted turn from unconfirmed recovery: it shows **Interrupted**, keeps messaging available for an explicit continuation, and never restarts work during Re-check state. Unknown or contradictory recovery stays blocked. A worker exit the running service could not confirm is re-checked by the service itself, with restart recovery's process evidence and backoff; once no engine process works in the project it is settled without a restart, and an Automatic task that only that exit held continues by itself. See [task state confirmation](docs/cortex-workspace/local-task-execution.md#recorded-data-and-pending-questions).

The desktop New task composer shows **Where the task will work**. It shows the selected project folder, the branch and local changes last read for that checkout, and other tasks' states when confirmed. Choose how the task uses the project folder or a separate worktree before saving the draft. See [local task execution](docs/cortex-workspace/local-task-execution.md#separate-worktrees).

Workspace supports editing a never-started task's saved request and adding drafts to an active sprint. Agents can also propose replacing a draft’s attachments or renaming a kept started task. Each proposal needs the owner’s approval. Close sprint puts the sprint and its tasks in the Archive together, including drafts, and stops its queue. Started tasks need current completion evidence or an explicit owner closure. Disputed records, unsettled executions and ongoing merge or pull-request operations block closure. Closing discards nothing. Restoring a task returns it to the project without a sprint. The separate Delete sprint… action permanently removes the sprint and all its tasks after confirmation, stopping running work first. Clean app-created worktrees can be removed; other worktrees are kept with their paths shown. The project folder and Git branches are never deleted. Unconfirmed stops leave a visible, retryable deletion instead of claiming success. See [editing and sprint closure](docs/cortex-workspace/local-task-execution.md#editing-saved-tasks-and-closing-sprints).

Workspace animates a loader only while its work is pending (a sweeping bar on the pressed control, a stepped turning icon for loading and working states), using transform and opacity only, paused in hidden windows and tabs out of view, and never on an idle screen. Conversation history is reused by task/execution version, and slow Git completion publishes facts rather than starting another full refresh. When Git previews exceed the reply limit, Workspace can still show branch, commit and file summaries with the diff hunks omitted. See [CPU measurements and limits](docs/cortex-workspace/performance.md#recorded-on-the-reference-machine).

Workspace action acknowledgements no longer wait for a full workspace refresh. Task and sprint actions
reconcile their own project in the background, with a separate Updating confirmed state notice; only
confirmed renames and queue controls update locally. If an acknowledgement interrupts a workspace refresh,
reconciliation rereads every project before clearing the synchronization notice. Facts and task-detail
updates delivered by the window's own follow-up reads during reconciliation are applied after it, ordered
by when each read began (a facts read that began earlier never replaces one that began later), instead of
starting another read, so a slow machine cannot keep reconciliation running; the notice stays until that
reconciliation's late board and facts replies have arrived (at most 10 s). Facts that carry no read order
still queue a fresh read of their project. Starting automatic title generation is not a reconciled action:
a saved task keeps its description label as its temporary title, nothing shows as updating while the title
is written, and the written title replaces the label in place when the background job saves it. Project
facts combine product and worker reads into one helper call, while Git reads overlap. Writable store
initialization adds activity/operation lookup indexes without changing format 12; inspection opens remain
non-mutating. See [action latency measurements](docs/cortex-workspace/performance.md#action-latency-recorded).

Workspace now executes standalone Git inspection/actions, folder search, private machine settings/logs and
conversation/sprint JSON operations in its Rust service, without a Python helper process for those
operations. Core-owned repository baseline/checkout reads, saved attachment reads, linked-store disk
accounting and runtime-writer-checked file operations now use Rust Core directly. Explicit workflow
descriptions, maintenance jobs, retention cleanup and two-phase sprint deletion also run natively. Saved
draft edit/settings/rename, target selection, reopening, archive restoration and sprint linking now run
natively for materialized checkout options, retaining existing replies and Start arbitration. Owner
close/archive, automatic-ready/merged presentation updates and conflict handoff now also run in Rust with
offline Python-oracle reply/state comparisons. External closure rechecks execution/session/owner evidence
and live workers under Start arbitration; these overlays never complete the runtime or certify checks.
Earlier native integration coverage refused unconfirmed/stale overlays, observed already-landed content and absent
or non-result runtime bindings natively, with exact offline Python reply comparisons and no saved-state or
Git mutations. Completed bound results now use the existing native result/source validator for a narrow
local squash in that comparison: a clean, already-committed project-folder source into an existing clean target worktree,
with the target already an ancestor and no
checkout cleanup. Reply/state/Git comparisons include real commit-hook failure and changed-HEAD uncertainty. That earlier comparison did not cover the current bound-worktree path. For a dedicated worktree, confirmed local squash uses committed source and a safe target; **Delete worktree folder** defaults on when safe, removes only the clean owned folder, and keeps the branch. After you fix a dirty or busy worktree, refresh the project and confirm **Close and delete worktree folder** again. The task stays closed and the folder is not reopened for Code, Changes or Git. See [the native machine boundary](docs/cortex-workspace/local-task-execution.md#native-machine-boundary).

Owner task deletion (`product.task` actions `purge` and `clear_old`) now uses Rust Core for materialized
checkouts, with unchanged reply and saved-state shapes compared against 117 offline Python cases.
Confirmation, cutoff, archive/unmerged-work checks, unknown Start and exclusive store-access fences remain
enforced. Native Core additionally refuses a still-running worker node even when a legacy terminal task
row would allow deletion. Reclamation failure reports committed deletion rather than inviting replay;
dirty or unproven worktrees remain kept. Owner acceptance and archive-discard answers now also run
natively within the existing evidence/materialized-checkout boundary: 110 offline Python comparisons cover
replies and persisted state, including result-version, source, review, acknowledgement and
unobservable-work refusals. Acceptance revalidates under Start arbitration through its private save;
neither action completes the runtime, invents check evidence or deletes work. Manual Accept waits
on its own service lane while the connection stays open, subject to checkout, Git and storage
observation limits. File-conflict choices
(`resolve_block`) now also run in Rust for materialized checkouts, using literal Git paths,
descriptor-relative saves and durable unknown-effect fences. Thirty-six offline real-Git captures compare
replies, JSON/SQLite state and file/index outcomes; native Git failures retain sanitized messages instead
of Python stderr. Merge finish/abort now also run in Rust on the materialized-checkout boundary, with 38
offline real-Git comparisons and durable no-replay protection for uncertain
commits, aborts and overlay saves. Unsupported legacy projections/evidence still delegate only before effects. See [manual file resolution](docs/cortex-workspace/local-task-execution.md#native-manual-file-resolution) and [merge finish/abort](docs/cortex-workspace/local-task-execution.md#native-merge-finish-and-abort). See [the deletion boundary](docs/cortex-workspace/local-task-execution.md#native-owner-deletion).

Engine connection setup runs in Rust. The service checks native-account status with fixed commands and discarded output, and stores generated API keys only in private files. See [engine connection setup](docs/configuration.md#retained-engine-connection-setup) and [catalogue refresh](docs/configuration.md#native-launch-capable-catalog-producer).

OS-keyring validation and launch-capable catalog refresh require an actual provider observation. An unavailable provider/helper refuses without changing credential state or creating catalog logs/snapshots; it is not treated as a keyring import failure. Stale-revision refusals remain native.

Project settings reads (`project.config.read`) now also run in Rust: project-only routing, its exact byte
revision and saved policy ceiling retain the Python editor shape. Offline Python fixtures compare replies
without a helper or engine; reads do not initialize a missing store, update configuration or inspect
credentials. Project saves (`project.config.save`) now validate and persist routing/ceilings in Rust, with
revision locking, atomic file replacement and Core transactions. Offline comparisons cover replies and
persisted bytes; uncertain writes never fall back. Machine-wide
[config.save](docs/configuration.md#native-machine-saves) now selects Rust for routing, defaults and MCP
with no Python fallback. Socket regressions compare 224 complete offline Python reply/file observations,
including malformed-input error envelopes, and assert no helper invocation. Native storage and
exact-number bounds fail closed. Defaults files are individually atomic. Pre-save MCP discovery
(`config.mcp.discover`) now also runs natively: it only initializes a contained server and lists its
tools, retaining the existing reply shapes, budgets and sanitized descriptions. Offline Python comparisons
and disposable native containment/process-cleanup tests cover this boundary; no server definition is saved
and no tool is called.

Unactivated task facts read private overlays, saved task options, waiting controls and
informational-answer controls through Rust Core. Completed-work controls also read report integrity,
current-plan review verdicts/waivers and missing, stale or digest-less verification natively. Provisioned
worker-check disclosures and obsolete-revision rerun records also read natively. Current rerun controls
without a reviewed source digest now read pending, failed, ambiguous and same-owner technical outcomes
natively; a recorded success alone never closes a check. Source-bound literal-gap reruns now revalidate
current source, exact request/start/finish records, private complete output and the author's publication
in Rust. Final-verification gap closures also validate unique exact runtime starts/outputs, reviewed
current source and the recorded gap author's completion/publication; later pending or failed reruns
supersede those closures. The 135 offline Python-oracle cases compare machine read/facts controls without
a Python helper at test time. Matching missing-command/tool blockers can carry across owners only for the
unchanged exact target and source; neither an absent source nor a recorded success alone proves a pass.
Standalone worker history now reads attempt identities, status, selected tool/edit/command activity,
guidance delivery and confirmed route chains in Rust, including bounded two-position continuation.
Coordinator detail history also reads retained messages, plans and
selected tool activity natively, with session-bound high-watermark cursors, original byte budgets and confirmed route labels. Current source-bound verification now also reads natively in plain folders and Git checkouts using the exact legacy manifest/digest format, including drift and unavailable-source refusals. Git file selection uses a fixed read-only Landlock command in ordinary checkouts and linked worktrees. It includes tracked files and non-ignored untracked files, so ignored build output does not consume the bounded fallback scan's entry budget. See [local source verification](docs/cortex-workspace/local-task-execution.md). Receipt-derived failed/passed rerun targets, potentially authorized pass receipts, claimed failed-check withdrawals, alternate timestamp forms, unsupported coordinator display shapes, large or malformed evidence and unmaterialized legacy worktree options still use the retained Python provider. This remains a partial migration; native reads do not accept unverified work.

Workspace checks native updates separately for each open project. Local commits wake that project's reader, and Linux home stores can also wake it on WAL activity from another process, including a separate ACP agent. Bursts share a trailing read, and each reader keeps its 250 ms fallback. See [native desktop reads](docs/cortex-workspace/consistency-and-recovery.md#native-desktop-reads).

Workspace Git keeps the last known checkout visible while refreshing repository details; a pending read never means the folder has no repository. Opening or returning to a Git tab and focusing the window request fresh facts automatically, with visible-window polling for external changes. Untracked dependency/cache files are shown when Git does not ignore them; only private helper state is excluded. Above 2,000 untracked files, wholly untracked directories collapse to one entry each, so an un-ignored dependency tree cannot make the Git tab unreadable. Commit sends one request, including when nothing is staged. Push resolves the confirmed display URL to a configured Git remote name before sending, and refuses stale or ambiguous destinations. Workspace Git status, diff and log inspect raw content without requiring installed clean/smudge filters. Write commands retain normal filter and hook requirements; repository configuration is not changed.

In Hybrid and Automatic sprints every queue hold has one next actor. Anything the assigned agents can fix (a stale result, an unfinished check, a run that failed with every effect known) goes back to the coordinator by itself, bounded and deduplicated, and continues with fresh review and verification. Only a real owner decision pins a card above the task's message box: what you are asked to allow, a primary action after which the queue finishes by itself, and a separate **Close as is…** with confirmation. A held task whose command outcome is not yet confirmed waits for the runtime to settle it; an effect the runtime can never confirm is offered only the actions the service accepts, and its **Close as is…** records that effect as unknown, never as done. A refused card action stays on the card in plain words and is not offered again for the same hold.

Ready desktop results that are not yet accepted retain an explicit Accept control in Conversation and the diff review, separate from committing or merging; an Automatic-sprint result that the queue accepted shows its automatic acceptance instead. While the runtime is still finishing a result, early check observations show a waiting state and leave Accept off. Same-branch tasks use Finish and Commit wording in review, the sidebar and inspector as well as their action controls; completed inspector outcomes appear once. Finished worker summaries unescape prose consistently, and worker notes use the full activity column rather than the icon column.

When Cortex can link a reused Cargo test executable to a build from an older checkout digest, it rebuilds the selected test in a private target before relying on the result. [Supported Cargo checks and evidence](docs/project/verification.md)

If the workspace scan races a concurrent edit during acceptance, Cortex can retry it once. If a complete observation is still unavailable, the queue retains the completed result and explains what to check before retrying acceptance. [Result acceptance and workspace observation](docs/cortex-workspace/testing-and-acceptance.md#result-acceptance-when-workspace-observation-fails)

Workspace's local data API exposes retained coordinator messages and tool activity
with bounded continuation, plus confirmed model/effort labels for task and worker
projections. Worker views automatically read every available history page on open and retain activity across refreshes of the same attempt. Checkout labels say Project folder, with the branch shown separately; the project title shows the current open branch, not the Git default.
Review controls read committed runtime WAL data, so an active store does not falsely disable Accept.
Unknown routes remain absent rather than inheriting machine defaults.
Each worker shows its own engine and model, the ones its engine session confirmed
at start (for example `Codex · Sol, Medium`). The coordinator's model appears only
for the coordinator; a worker without a confirmed route reads Not confirmed.
A connected machine can still have an unconfirmed task. Its notice offers **Re-check state** and **Open
Diagnostics**. If the saved records disagree, you can confirm **Close as is…** to close the task without
verifying it, changing its execution or repeating anything. The disagreement remains visible after
restart. The Board and List group it under **Closed, not verified**, separate from **Done**.
See [recorded activity and routes](docs/cortex-workspace/local-task-execution.md#recorded-data-and-pending-questions).

Workspace settings include release updates, native/API-key engine connections and
a Russian/English dictation switch with separate status for each on-device model.
In-app release updates require an Ed25519
signature over the archive checksum; Dev updates remain manual. Add project also offers Clone from GitHub or
an absolute local bare Git repository path.
See the [desktop control map and verification limits](docs/cortex-workspace/maintenance-and-controls.md).
Alt+Left/Right navigate Workspace history in the native window. Published worker
reports stay open across background refreshes and display the whole report as formatted Markdown, including tables, lists and code. Worker and coordinator cards keep recorded model/effort visible in the full activity view; missing values are not invented. Saved profiles show their actual policy sections.
Removing and re-adding a project restores its retained history even when the projection has not changed.
New task worktrees use readable description-based names instead of transport ids;
existing checkouts keep their saved paths when the default root changes. Work waiting
for merge confirmation keeps its owner-action highlight. Result cards separate headings,
paragraphs, quotes and code, and omit empty outcome counters. On the local desktop,
video and subtitle file links offer **Open in default app** without leaving the result.
A relative link can wait for the task’s checkout in the popup and offers **Retry** if the path cannot be confirmed. If the handoff fails, the popup shows why and lets you copy the path or try opening it again.
Drag from a link label or path to select it and copy it as plain text. On touch screens, press and hold the link to select it; when the browser cannot start selection on a link, Workspace offers **Copy link text**.
Clock times and ratios in prose stay text. An ambiguous file reference such as `reports/2026.csv` becomes a link only when that exact file is listed in the checkout.
See [Result links](docs/cortex-workspace/local-task-execution.md#result-links).
Plain project folders support tasks and result acceptance without Git: a folder in no repository is observed by walking it (same hashing, exclusions and bounds as a repository; nothing is ignored), so baseline, review change lists, verification and completion work there, while a repository Git cannot read still stops the task with a stop question naming that cause. Opening plain folders and reading files or snapshots does not require an installed Git executable. Git initialization is explicit and requires Git;
local Commit, squash merge and task closure need no remote. Local-only repositories omit network controls and push/PR wording; generated commit messages are English independently of conversation language. Task actions open the actual checkout in the detected editor, with a visible reason when unavailable. Worktree settings allow writable external `.cortex/worktrees` folders, retain refused drafts with a persistent reason, and never move existing checkouts. Diagnostics list each failing check and its recovery steps, including in Copy report. Accept binds the reviewed runtime-evidence version while displaying its result number; late progress/transcript updates do not invalidate unchanged work. Refused or unconfirmed acceptance stays beside the result with a **Refresh result** action, even after its toast closes. Refresh result rereads that project's review state and keeps the confirmed sidebar on screen.
Independent reviewers can check which files from their review packet still need
reading, including files that changed after the packet was prepared. The
review submission binds its own fresh evidence.

Withdrawn probes do not count as failed worker checks. The first result refusal for unmet checks names their receipts, open reasons and available next steps. If a rerun is unsafe, a worker can submit a recorded failure with a concrete blocker and identify unfinished work; the original check evidence stays visible. Check programs are probed in the real verification
environment before accepting a plan, a bare name on the same search path worker commands use (project tool
folders, then the owner's tool search path: the `PATH` read once from the owner's login shell plus folders
added under Diagnostics, Tool search path, then the existing usual per-user tool folders it lacks such as
`~/.cargo/bin`, `~/.local/bin` and the default nvm/fnm/Volta Node, so `cargo`, `node`/`npm` resolve as in
the owner's terminal); workers can declare checks early through the same preflight. Probe launch failures
remain unavailable observations, not false missing-program diagnoses. Missing tools require
project-private installation or an executable alternative, with an immediate owner question when neither
is possible. Review separates human-only items as **Check manually**, outside outcome counts and
acceptance blockers. Rerun is available only for recorded commands, with fresh output and a bounded
deadline. Accept and Finish list each skipped check as **Not run** with its reason, including a policy
refusal. Legacy technical check blockers remain honest evidence and allow explicit acknowledged
acceptance; an informational answer needs no invented tests. Before recording a follow-up answer
that relies on an existing review, the runtime compares the current checkout or reviewed files with
the saved review. A change keeps the task in planning for fresh verification. Once the runtime's
own verification of a native result's current version passed on the unchanged folder, the workers' and reviewer's unconfirmed or
not-run self-reported checks are listed as notes on the result and do not block Accept; a self-reported
failure, a policy-blocked check or failed runtime verification
still does. Sprint creation offers Project folder or Separate worktree, just like a single task. All tasks
created from its plan inherit that choice; worktree mode prepares a separate worktree per task on explicit
start. New Sprint supports project `/skills` and `@files` like New Task. The sprint opens directly in
Conversation, with the brief and startup status while the read-only planner loads. The planner stays out
of the sidebar; saved history and recovery actions remain on the sprint. Create tasks saves drafts, and
only an explicit task/queue start executes them. Planned tasks carry only their
own item's scope and relevant plain-text owner answers, not sibling work or internal conversation records.
Explicit unanswered owner questions belong to the relevant item. Review previews new text files as
additions, preserves the implementation summary on no-file follow-ups, and retains unchanged missing-tool
recovery. Local integration stages only non-helper user paths and restores prior staging if saving fails.
See [local review and Git behavior](docs/cortex-workspace/local-task-execution.md).
Clickable controls use a pointer; disabled controls use the default cursor and text fields keep the text cursor.
Ready to merge distinguishes local content already in the target branch from its last-fetched push status.
Already-contained work offers owner-confirmed closure, not another merge. Shared-checkout tasks on their
target branch use recorded task-file evidence: committed content offers closure even after later sibling
edits; known pending files offer Commit to that branch without sweeping other files into the commit.
Unknown attribution offers Close as is or Done outside the app, never a same-branch merge. Board cards cannot
be dragged. Choose “Done outside the app…” from the task actions menu or command palette. On a
paused run the confirmation names the process that still needs to stop. Once the runtime confirms
its exit, the owner can close the card without a Git commit. The sprint queue stays paused, and
files and recorded review and verification evidence are preserved.
Ordinary run closures without acceptance have a closing step: a failed or cancelled run offers
Close task… in its title band, a runtime result that can never be accepted offers Close as is…, and
Finish on a runtime stop question an earlier version stored counts as the owner's close as is (not verified), so it archives
and settles its sprint. Done tasks offer Archive without another confirmation. Other retained tasks,
including those with conflicting records, can be archived after confirmation without satisfying a
dependency. Restore does not start work; use Start, Resume or Return for rework as applicable.
See [Archive and service-owned work](docs/cortex-workspace/local-task-execution.md#archive-and-service-owned-work).
Pointer and keyboard focus keep their behavior without adding decorative outlines or shifting controls.

A sprint is planned by its own read-only planning task in the project folder,
shown inside the sprint with its conversation and workers. The board identifies
the planning task from creation, before the sprint links it. It studies the
project (read-only specialists only, no file changes), submits a plan of any size
through a runtime-validated tool (in parts when large), and every plan gets an independent review before the
sprint shows it for approval. Ask for changes in the sprint conversation; Create
tasks then materializes the approved plan and the planning task closes as done.
The service publishes the sprint and its drafts against a durable project-store
receipt. After an interruption, an uncommitted publication is shown as the
previous plan and can be retried. A committed Create tasks returns its original
task identities on retry. [Creating a plan's tasks](docs/cortex-workspace/local-task-execution.md#creating-a-plans-tasks)
See [sprint planning limits](docs/cortex-workspace/local-task-execution.md#sprint-planning-limits).

Typed sprint dependencies let a plan name the exact version of a Markdown or
JSON output a later task needs. The runtime checks the current immutable
publication, independent review and verification before starting the consumer.
Closing an already verified producer preserves that exact output for handoff.
Automatic keeps the queue paused while the same required output remains unavailable.
[Typed sprint dependencies](docs/features/orchestration/index.md#typed-sprint-dependencies)

Plans now bind each typed output to one producer node before dispatch. A legacy
single-producer plan remains readable through inferred ownership; ambiguous,
duplicate or unknown ownership is refused. When a worker failure belongs to
another role, the runtime uses one scoped, authenticated handoff-coordinator
attempt and then returns to ordinary recovery if it cannot complete. Review
findings are checked against real nodes and declared paths, and cross-cutting
findings are sent to every affected branch. Durable waits retain their reason,
next actor and resume condition across service restart; unknown effects remain
held and are not replayed.

An existing Workspace task and its conversation can be continued after installing
the updated Dev service. Loading a saved session replays its recorded history;
the next owner message or settled checkpoint uses the new runtime rules. Accepted
plans and published results are not rewritten retroactively, and a lost engine
process is not silently reattached. Legacy incoming ACP chats that are read-only
remain history; they require a new session for new work.

In **New task** or **Knowledge and skills**, enter a [task title before saving](docs/cortex-workspace/local-task-execution.md#automatic-task-titles) to skip automatic naming. If you leave it blank, Workspace saves the task from its description and requests a title in the background. Saving a draft does not start the task. Long saved descriptions open in full in the task conversation and in [Edit task](docs/cortex-workspace/local-task-execution.md#editing-saved-tasks-and-closing-sprints); the board only carries a short preview when the full text does not fit.

Workspace reads as a conversation on every page, and every message box is one shared composer: Attach and
Voice in the same places, model and effort where an engine is called (never in an answer, which continues
its session), and a paper-plane button named for what it does (Send message, Send answer, Save draft,
Create the task). Typing `@` suggests the project's files and `/` at the start of a line suggests the
screen's commands and the project's skills; what is picked is plain text in the message (a command runs
instead), see [what a message sends](docs/cortex-workspace/local-task-execution.md#file-mentions-commands-and-skills-in-a-message).
Questions are answered inside the conversation (an answer may combine a chosen option, the owner's own
words and attached files, and the answered question shows its files), questions asked together in one form
with one Send answers button, Home shows one Needs you list and the Inbox the same list for every machine,
a board card shows one fact and one next action, controls side by side share one height and centre their
labels, and the interface no longer names the program. Pages reflow down to phone width without scrolling
sideways. See [Conversation adoption](docs/cortex-workspace/SCREENS.md#conversation-adoption).

The shared composer uses native text selection and undo while focused. Typing three backticks on a new line pairs the fences and puts the caret between them. Enter on the closing fence continues on the next line.

Workspace forms for messages and new work support dropped files,
clipboard images and picked files (eight files, 4 MiB combined), shown as removable chips with image thumbnails. Queue Edit
restores both text and files. Each file is uploaded once, when it is attached, and kept as a private content-addressed file on the machine; messages, commands and reads carry a reference to it, and its bytes are read only when it is opened. Open an image from a draft, edit form or sent message to view it full screen, zoom with the wheel and drag to pan; Esc and the corner X close it. Save a copy through the system's save dialog; an answer's files are kept as long as a message's, until the task is deleted; local JSON frames are bounded to 8 MiB. See [attachments](docs/cortex-workspace/local-task-execution.md#attachments).

When a large paste cannot fit the attachment limits, a started task with a bound checkout on a supported local Workspace offers to save it as a project file, up to 64 MiB. Confirmation names the checkout and exact path and warns that the file may appear in Git. The draft then refers to the file; it is not sent automatically. Unbound drafts and unsupported surfaces keep the text for the owner to save separately.

The hourly Workspace maintenance pass removes only old, closed entries in the known `engine-logs`/`agent-crashes` producer formats, after private ownership, newest-file age and one `/proc` liveness snapshot pass; uncertain shape, closure, ownership or active evidence is retained.

Workspace supports on-device Russian and English dictation (Ctrl+D or microphone), with live
preview, Cancel, Insert and an explicit Insert and send action. Choose RU or EN in
Settings → Voice input; only the selected model downloads on first use, and audio stays local. See [voice input](docs/cortex-workspace/local-task-execution.md#local-voice-input).

Workspace includes a local project terminal (Ctrl+J): your own shell, owned by the
machine service, with retained output across window closure. It starts in the registered
project, not a task worktree; the worktree-local terminal action is disabled with that reason. Close shell stops its
jobs; it is full owner shell access, not a sandbox. The desktop notifies when something needs the owner outside the task or sprint on view, subject to the desktop notification service and the Appearance settings. Notifications name the work, not question bodies; failed delivery stays explicit in the app. The machine service raises them, also while no window is open, for questions, stopped tasks, results to review, failed tasks, planning questions and paused sprints, each kind with its own setting; clicking one raises the window, or starts the app, on that place ([notifications](docs/cortex-workspace/SCREENS.md#notifications-desktop)).
See [terminal limits](docs/cortex-workspace/security.md#owner-terminal-built-local-linux).

When you answer a coordinator question, Workspace records the answer and resumes planning, even if the service restarted while waiting.

Workspace resumes queued work after answered questions but does not override an owner pause. In Hybrid and
Automatic, a result that passes the manual Accept rules is marked as automatically accepted in its review,
result card and conversation. Automatic also finishes it on the current branch before releasing
dependents. If Cortex could not fully observe an earlier writing turn, the finish hold names that
gap and asks you to inspect the staged, unstaged and untracked files. When the accepted checkout
already matches the target tree and index exactly, Automatic can finish without a commit. A complete
match to the first execution checkout also allows a no-op finish while preserving pre-existing
changes. Accept stays a manual owner
action in manual sprints. The sprint's current run mode decides:
switching to Manual stops automatic acceptance of results not yet accepted, and switching to Automatic
accepts waiting results that pass. Automatic acceptance also needs the runtime's passed verification and
no owner resolution of the task. After upgrading to 1.0.6, a result checked by an earlier build whose
project folder holds empty directories inside Git-ignored folders reads as changed once (it loses Accept,
an accepted but unmerged result is refused as stale, and an automatic sprint pauses on it); run its checks
again before accepting or merging it. A result with an open check, a stale or missing result, or an
evidence warning is not accepted; the queue sends it back to the agent when it can be repaired and
otherwise pauses with a pinned owner decision. Merge and PR creation always need owner confirmation.
Skipped executable worker checks run automatically; check
reruns, including the native desktop button, use retained commands and real verification receipts, not model promises.
See [service-owned work](docs/cortex-workspace/local-task-execution.md#archive-and-service-owned-work).

---

Routing marks stored references to disabled models as inactive without deleting them; its enabled-model picker excludes denied models. Routing settings use each exact model's observed effort levels, including ordered effort ladders. Unknown levels are marked; saved unsupported values remain visible and unchanged. See [configuration](docs/configuration.md#manage-settings-in-paseo).

Automatic workers, including reviewers, can switch to another configured engine when their preferred connection loses authentication. The replacement reviewer uses the same review packet and independence rules. If a coordinator’s first request is refused before any work, it can retry on a different eligible account. Workspace shows the affected engine and offers native sign-in on the computer.

Workspace reserves a stable checkout for independent review of project changes and for host verification. Reviews of sprint plans and sprint revisions, and reviews with no project changes to certify, neither wait for writers nor take a new checkout reservation. A sprint revision review preserves the task's existing reservation after the current revision passes host verification. A review of project changes requires and binds only the task's own changes: files its tools wrote and paths that changed while its commands or writing-engine turns ran. Other uncommitted files in the checkout are listed as context and never refused, re-bound or invalidated; an edit of one of the task's files, by anyone, still makes Cortex schedule fresh review within its review-cycle limit. When a command's or turn's changes cannot be recorded completely, the review still requires only the task's recorded changes; the packet tells the reviewer that unattributed files are context. A worker that ends its turn with a pending command can receive the final receipt in the same session. Reopened reviews include the task’s recorded writes from earlier plans and identify paths whose contents have since changed. Changes to git-ignored files (build outputs, dependencies, caches) do not make a review's change list incomplete; when the list still cannot be enumerated, the reviewer approves what it read and the result carries a "Check manually" limitation instead of a refusal. Local desktop builds reuse Cargo artifacts and npm downloads across invocations. See [desktop packaging](docs/project/packaging.md).

Workspace can use a dedicated worktree for an independent writer while another
task's review holds the project checkout. It requires a clean checkout,
disjoint file scopes and enough measured time savings to cover the extra
work. Final review and verification use the integrated project checkout.
See [checkout scheduling and integration](docs/features/workspaces-and-integration/index.md).

## Table of contents

- [What Cortex is](#what-cortex-is)
- [How orchestration works](#how-orchestration-works)
- [Why use orchestration](#why-use-orchestration)
- [Platform support](#platform-support)
- [Install in Paseo (recommended)](#install-in-paseo-recommended)
- [Other ACP clients](#other-acp-clients)
- [Configuration](#configuration)
- [Documentation](#documentation)
- [Development](#development)
- [Security](#security)
- [License](#license)

## What Cortex is

Cortex is an [ACP v1](https://agentclientprotocol.com) stdio agent (the Rust
`cortex-acp` binary) — it is not a plugin that runs inside another agent's
process. Any ACP-speaking client (Paseo, Zed, or others) launches Cortex as a
subprocess and talks to it over stdio. Internally, Cortex opens its own
outgoing ACP sessions against other coding agents —
[Codex](docs/features/codex-engine/index.md),
[Claude Code](docs/features/claude-engine/index.md), and the optional
[OpenCode v2](docs/features/opencode-engine/index.md) — and drives them
itself, inside the exact project your client has open.

Exact adapter support includes Codex ACP **2.6.0** (Codex 0.166.0) and Claude ACP
**0.107.0**, with **2.3.0**/**2.1.1** and **0.97.0**/**0.88.0** retained for rollback.
Both newer adapters retain Cortex's ACP v1 path; source qualification and no-paid initialization do not
establish paid CLI or desktop behavior. See the engine pages above.

The runtime, not any model, owns the task lifecycle: scheduling, dependency
resolution, write-conflict serialization, permissions, mandatory independent
review, verification, and completion. Models propose plans, carry out the
assigned work, and report evidence back — they cannot grant themselves
access, skip review, or declare a task finished on their own say. See the
[architecture overview](docs/project/architecture.md) for the full source
map.

## How orchestration works

The runtime records Direct, Fast, Collaborative or Deep from the answer path or accepted plan. Review risk adjusts the review scope and repair budget. Fast uses the current independent-review rules. The runtime can amend unclaimed graph nodes during execution and schedules ready nodes using comparable project timing evidence when available. See [execution modes and review risk](docs/features/task-lifecycle/index.md#execution-modes-and-review-risk).

```mermaid
flowchart LR
    U["You, in Paseo"] --> C["Coordinator\n(plans, answers simple questions)"]
    C -- "structured plan" --> S["Runtime scheduler"]
    S --> W1["Specialist worker\n(engine/model A)"]
    S --> W2["Specialist worker\n(engine/model B)"]
    S --> W3["Specialist worker\n(engine/model C)"]
    W1 --> RV["Independent reviewer\n(fresh session)"]
    W2 --> RV
    W3 --> RV
    RV --> VF["Final verification\n(documented project checks)"]
    VF --> ST["Private home store\nreports + pipeline, newest first"]
```

1. **You talk to the coordinator.** It is read-only: it can answer a simple
   question straight from what it can already read, but any change,
   investigation, or capability outside its own role becomes a specialist
   assignment in a structured plan instead. See
   [capability-based delegation](docs/features/roles-and-delegation/index.md#capability-based-delegation).
2. **The runtime validates the plan and schedules workers.** New execution
   steps use Explorer for investigation or General for implementation, with
   competencies suited to the work. The runtime schedules independent review,
   verifies the result and selects the engine, model and effort from the
   current catalog, task tier, work kind and routing policy. See
   [automatic routing](docs/features/routing-and-fallback/index.md#automatic-worker-routing-tiers-model-hints-and-ranking).
3. **Independent specialist workers run in parallel**, one ACP session per
   worker, each on the engine/model the runtime picked for it. One chat
   session runs up to four workers at once across every engine and role. The
   host can lower that ceiling. Ready nodes are claimed by estimated remaining
   time when the project retains comparable measurements, or by remaining chain
   length when it has no matching history. Workers waiting for the same engine
   connection start in claim order. If the store is briefly busy when the runtime
   claims more work, the current workers keep their sessions.
   Workers whose declared write scopes overlap are serialized so they never
   race on the same files; read-only and non-overlapping work runs
   concurrently. See
   [plan submission and scheduling](docs/features/orchestration/index.md#plan-submission-and-coordinator-polling).
4. **A fresh, independent reviewer checks the diff** before anything counts
   as done, unless a plan genuinely changed no project file. The reviewer
   never wrote the code it is reviewing. A plan may contain up to 64 coordinator
   steps. The runtime can still add the reviewer and any required fixes at that limit. See
   [review and verification](docs/features/index.md).
5. **Final verification runs the project's own documented commands** —
   tests, type checks, lints, whatever the plan declared — against the real
   checkout before the task can complete. A failing or unrun check blocks
   completion; it is never silently waived.
6. **Everything is recorded locally.** Immutable Markdown reports and one
   newest-first pipeline document per task live beside the SQLite index in
   your private state directory. The checkout carries a small Git-ignored
   location marker. Include `~/.local/state/cortex/projects/` (or your configured
   state location) in backups to preserve release task history. These records
   stay on your machine, but getting there still means running the engines
   you chose, and some of those engines send your prompts and project
   content to an external AI provider under that provider's own policy. See
   [storage and recovery](docs/project/storage.md) and
   [PRIVACY.md](PRIVACY.md) for exactly what stays local versus what a
   provider processes.

## Why use orchestration

- **Parallel specialists instead of one long linear thread.** Independent
  pieces of work run as separate workers at the same time, instead of one
  agent doing everything serially.
- **The right engine and model for each job.** Routing is computed by the
  runtime from real catalog data, task tier, and work kind — not guessed by
  whichever model happens to be talking to you.
- **Mandatory independent review.** A worker's own output is never
  self-certified; a separate reviewer session checks the diff first.
- **Verification before completion.** A task cannot be marked done until the
  project's own documented checks actually pass against the current code.
- **Durable, recoverable history.** Reports and the task pipeline are
  immutable Markdown files plus a SQLite index in the project's private home
  store, so you can inspect or recover task history without
  relying on client-side chat memory.
- **Permission and scope control.** Writers get a declared scope that
  serializes conflicting writes; read-only roles (including the coordinator)
  cannot write the project at all; Development/Guarded/Auto access modes
  control where a writing worker may write and which engine-tool reads, writes
  and deletions ask you first. Eligible Development/Auto writer commands can
  see the host and write the live checkout. Ordinary command reads are not
  limited to the project, and native engine processes do not run in a general
  filesystem jail. That engines read what you can read and use the host network is
  your decision, not a gap. Cortex's own `.cortex`/`.cortex-dev` state, Git
  control files and credential files are subject to the policy of the tool used.
  Auto can allow eligible native requests without asking, but native writes to
  live store files are refused in every mode, as are native write, delete and
  execute requests from read-only roles. A writing Codex worker runs in a Cortex permission profile
  that keeps those Cortex paths and common root credential files read-only in its
  sandbox, so its patch there asks instead of writing silently (a credential file
  under another name is still written without asking). See [permissions and containment](docs/features/permissions-and-containment/index.md).

Documentation never references internal task/assignment/report identifiers —
these pages describe product behavior, not how a particular run was tracked.

## Platform support

Orchestration is developed and tested only on **Ubuntu (Linux)**. Other
platforms (macOS, Windows, WSL) are untested and not currently supported;
expect to find and fix gaps yourself if you try one.

## Install in Paseo (recommended)

[Paseo](https://github.com/getpaseo/paseo) is the primary, recommended ACP
client for Cortex: it has a native Cortex provider plugin, shows per-worker
cards with live status and reported token/context snapshots, and is what
orchestration is qualified against. Missing context is explicit (OpenCode reports
it only at turn end); provider plan percentages are route-selection snapshots,
not live meters. Claude plan usage uses remaining reported windows such as weekly limits;
legacy session / 5-hour usage is ignored. Codex's own windows are unchanged.
Unsupported OpenCode plan usage stays unknown with a hint to
check the provider's account usage page. The steps below are exact commands from this repository;
for the local-checkout path, replace `/absolute/path/to/cortex-orch-acp` with
where you cloned it. Busy-message acknowledgements close their display message
before worker waiting resumes, so later worker cards do not wait behind that
acknowledgement for the whole task to end.

### Prerequisites

- **Ubuntu (Linux)** — see [Platform support](#platform-support).
- **Rust** (the pinned toolchain in `rust-toolchain.toml`, through `~/.cargo/bin/cargo`) to build the agent from a checkout; the agent itself has no
  interpreter or pip dependency. Run builds and tests under `umask 022`. The Git-hosted Paseo install builds it for you.
- **[Paseo](https://github.com/getpaseo/paseo)** installed and running.
- **At least one supported engine**, each with its own existing account or
  credential, set up independently of Cortex:
  - [Codex CLI](docs/features/codex-engine/index.md) (native ChatGPT login or
    `CODEX_API_KEY`/`OPENAI_API_KEY`), and/or
  - [Claude Code](docs/features/claude-engine/index.md) (native `claude
    /login` or an Anthropic API key).

  A native-account connection never has Cortex copy or store that login
  itself — it only runs the CLI you already authenticated. An API-key
  connection is different: the key you give Cortex is written to a private,
  owner-only secret file Cortex manages (see
  [Connect an engine](#2-connect-an-engine)); it is never logged or printed.
- **`git`** — only needed for the local-checkout install path below.

### 1. Install the plugin

The simplest path is a Git-hosted install straight from GitHub — no local
clone needed. With Paseo running:

```bash
paseo plugin install github:igovet/cortex-orch-acp:integrations/paseo
```

This installs from the repository's default branch (`main`). Use
`--ref <branch|tag|commit>` to track a different ref instead — for example
`--ref dev` for the active development branch.

If you already have (or want) a local checkout instead of a GitHub-hosted
install, clone the repository and run the local-checkout setup command
instead, which validates the repository-owned `integrations/paseo` plugin,
installs or reloads it in your Paseo daemon, and verifies it comes up
`running`:

```bash
git clone https://github.com/igovet/cortex-orch-acp.git
cd cortex-orch-acp
cargo build --locked --offline -p cortex-acp -p cortex-paseo-tools
scripts/cortex-paseo-tools.sh install-paseo-plugin
```

The local-checkout setup records this checkout's Rust `target/debug/cortex-acp`
entry and refuses before any change if it or `cortex-paseo-tools` is not built;
`--rust-binary` names another binary. The Git-hosted install builds the Rust
binaries in its plugin build step and stages them. See
[default launch](docs/project/native-incoming-acp.md#default-launch).

Both commands are idempotent and safe to rerun; neither touches unrelated
Paseo plugins or configuration. Each seeds the [default preset](docs/configuration.md#default-preset)
into absent `routing.json`, `defaults.json` and `mcp-servers.json` files; the Git-hosted
install does this in its bootstrap step. A fresh install also creates one profile named
`default` in `routing-profiles.json`, selected and shown as **Applied** in Cortex Settings.
The MCP entries (`codebase-memory-mcp`, `playwright`, `vivaldi`) start **disabled**, with
`/path/to/...` examples instead of personal paths. Install their executables and edit
those examples before enabling them; Cortex does not download or launch these MCP servers.
Every later Cortex agent start repeats the
same absent-only seeding and never overwrites an existing file. After either one, Paseo exposes Cortex as a
native provider named `cortex` for new chats — no separate generic ACP agent
registration is needed. See
[the Paseo provider plugin](docs/project/packaging.md#paseo-provider-plugin)
for the full Git-hosted install and update reference.

### 2. Connect an engine

**Automatic native-account setup (`codex-acp` and `claude-agent-acp`).** On
plugin or agent startup, Cortex seeds missing default-preset files and downloads
its own qualified adapters from the Workspace package bundle when present. Checkout-only installs can download pinned adapters in the background through npm into
`$XDG_DATA_HOME/cortex/engines`, or `~/.local/share/cortex/engines`. When an
engine's native login marker exists, Cortex registers its missing connection
and immediately loads its model list, without sending a model prompt. Existing
connections are preserved. The desktop banner shows active adapter preparation,
native-account connection or model discovery and clears on the next status
check after setup ends. Settings → Connections shows the last failure or
interruption beside the current adapter and connection status. A recorded
failure can include the stage and a safe diagnostic. Task launch warnings
reflect startup retries or failures of the affected execution.
Connections background checks retain connection rows and unsaved edits. Failed checks
mark the last known status and offer a retry rather than hiding the form.

Log in once outside Cortex with the engine's own command (`codex login` or
`claude` and `/login`). If automatic setup already finished without a login,
restart the plugin/agent or use *Add connection* with its opt-in switch. Removing
a connection disables automatic registration for that engine; only an explicit
*Add connection* restores it. *Download engine* remains a manual retry (native
Workspace npm is killed and reaped within its 30-second request budget). `CORTEX_ENGINE_UPDATE=off` skips the automatic setup pass. No credential
is copied, and OpenCode remains manual. Workspace prefers the verified adapter
bundled with its package. In release builds, Settings discovery, Download engine
and native-account recheck use the same `$XDG_DATA_HOME/cortex/engines` tree
(`~/.local/share/cortex/engines` only when `XDG_DATA_HOME` is unset). Workspace
Dev keeps its own adapter tree under its channel state directory.

Settings checks only that the engine's login marker file exists, not that the login
works, so press *Validate* on the new connection. Settings never asks for an API key.
OpenCode appears in the same list for its status only; enable it with *Enable OpenCode v2*
in its own section, and Cortex never downloads it. See [Manage settings in Paseo](docs/configuration.md#manage-settings-in-paseo).

**From the command line** (native account). The Rust setup tool
(`scripts/cortex-paseo-tools.sh`, the `cortex-paseo-tools` binary) registers a
native-account connection for an engine that is installed and already logged in
with its own CLI. It needs no install record, and it never takes an API key:
`--api-key-file`, `--api-key-stdin` and `--install-record` are refused (API-key
connections and install records are not offered by the Rust setup). Install the pinned
adapter first if needed, then register and validate it:

```bash
# Install the manifest-pinned adapter into Cortex's own engine root (explicit opt-in)
scripts/cortex-paseo-tools.sh install-engine --engine codex-acp

# Register the native-account connection (Codex or Claude's own CLI login, run outside Cortex)
scripts/cortex-paseo-tools.sh add-connection --engine codex-acp
```

Both commands print one JSON document; the registration reports the new
connection's id (`cn_xxxxxxxxxxxx`) — save it, the steps below need it.
`add-connection` does not import credentials: log in with the engine's own
native login first (`codex login`, or `claude` and `/login`), then confirm the
connection is ready:

```bash
scripts/cortex-paseo-tools.sh validate-connection --connection cn_xxxxxxxxxxxx
```

Re-run `validate-connection` until it reports a qualified, ready state before
pinning a route. Refresh the model catalogue once a ready connection exists
(`scripts/cortex-paseo-tools.sh refresh-catalog`), then pin a default route so a
new chat picks a model automatically, with no further per-task action:

```bash
scripts/cortex-paseo-tools.sh pin-route \
    --connection cn_xxxxxxxxxxxx --model gpt-5-codex
```

See [first-run setup](docs/project/packaging.md#first-run-setup) for the
full command reference. The former manual `record-observation` step was removed;
`refresh-catalog` replaces it.

### 3. Verify it works

```bash
scripts/cortex-paseo-tools.sh status
```

This only reads and reports current connection/route state — it is always
safe to run. Then open Paseo, start a new chat, and select the `cortex`
provider; you should be talking to the Cortex coordinator.

### Update

For the Git-hosted install:

```bash
paseo plugin update cortex-acp --check
paseo plugin update cortex-acp --yes
```

Add `--ref dev` (or whichever ref you installed with) to both commands if you
tracked a non-default ref.

For a local checkout, reinstall and reload instead — local directory sources
are reloaded, not updated with `plugin update`:

```bash
cargo build --locked --offline -p cortex-acp -p cortex-paseo-tools
scripts/cortex-paseo-tools.sh install-paseo-plugin
```

An update restarts the plugin process, which closes every open Cortex chat's
connection; reopening a chat shows a notice with its saved state, and
in-flight work is reconciled, not lost. See
[Paseo update and existing MCP registries](docs/project/packaging.md#paseo-update-and-existing-mcp-registries).

### Uninstall

```bash
scripts/cortex-paseo-tools.sh uninstall                                   # dry run, deletes nothing
scripts/cortex-paseo-tools.sh uninstall --remove-user-scope --i-confirm-removal
scripts/cortex-paseo-tools.sh uninstall --project /path/to/project \
    --remove-project-store --i-confirm-removal
```

User-scope uninstall clears Cortex configuration and non-project state while
preserving the channel's home project stores. The `--project` form removes a
legacy project-local store. To remove a home store, list it with
`cortex-acp project-stores list`, then use
`cortex-acp project-stores delete STORE_ID --confirm` with the listed ID. See
[uninstall](docs/project/packaging.md#uninstall).

## Cortex Workspace desktop (in development)

**Active work** filters the sidebar’s project and sprint tree to ongoing tasks and outstanding actions, including every task counted by the project’s **Needs you** badge. Both views share the project sort order, expansion controls and action menus. See [Sidebar views](docs/cortex-workspace/SCREENS.md#sidebar-views).

Local desktop [Code](docs/cortex-workspace/ide-and-git.md#code-editing-and-write-leases)
opens read-only until you select **Edit**. Saves require a file lease and a
matching disk revision. The lease coordinates with this project's structured
worker file tools; it does not lock out Git, shells, native engine writes or
other external writers. Local [language tools](docs/cortex-workspace/ide-and-git.md#language-tools)
provide Rust and TypeScript/JavaScript diagnostics and go-to-definition. Remote
and Android Code do not offer leased editing or language tools.

Starting a task is independent of other tasks in the same project, including retained waiting or recovering ACP tasks. Pending, unknown or running Workspace starts also do not block new ordinary ACP tasks. A duplicate start is refused only for that already-started task; a crashed start remains unknown without replay. Sprint queues still select tasks by dependency order and pause for attention. Manual Start does not enforce that order on the server. See [local task execution](docs/cortex-workspace/local-task-execution.md#choices-and-checkout).

Cortex Workspace is a desktop application being built alongside Cortex. Its local slice is built and
checked, but it is not released. A user-level service owns the Cortex agent process and talks to Cortex
through the `_cortex/workspace` extension method, in addition to the standard ACP methods. The service
listens only on a private Unix socket and opens no network port. The Ubuntu package is built in a Docker
container with `scripts/cortex-xtask.sh build-deb` (wrapped by `./scripts/build-dev-deb.sh` and
`./scripts/build-prod-deb.sh`); a local build is the dev channel. Releases start manually through GitHub
Actions: choose `main` for production (`v<debian-version>`, Latest), or `dev` for a separate dev
prerelease (`dev-v<debian-version>`, never Latest). Both appear in one release list. Dev and production
can coexist in the same project folder. Release and Dev use separate private home
state roots and share each logical project's channel store among linked worktrees.
The project-side `.cortex` and `.cortex-dev` directories contain location markers;
Dev also reserves `.cortex-dev/owner.json`. Dev opens only its own channel. Saved sprint plans can restore missing member drafts after an upgrade, without
reading release history; the queue pauses for review before any new start. Dev installs manually and has
no in-app updates. See the [release steps](docs/project/packaging.md#manual-workspace-releases). See
[Cortex Workspace](docs/cortex-workspace/index.md) for the design, the contract and the current status,
and [SECURITY.md](SECURITY.md) for its trust boundary.

Sprint planning failures appear in the sprint conversation and Inbox, with Retry planning and Change
request in the conversation. If the planner never started, retry starts a fresh planning task.
Replaced planners stay in task history but do not appear as ordinary Board work or send separate
notifications. An overlong original request can be shortened in place without losing saved answers or files. A planning
warning does not stop planning. See
[read-only sprint planning](docs/cortex-workspace/SCREENS.md#read-only-sprint-planning).

Workspace sidebar rows mark changes you have not opened yet: a task or sprint that came to wait on you, a run that ended, or a finished sprint. Opening the row clears the mark. Opening a sprint board acknowledges its member updates in the sidebar while preserving the unread marks on the individual cards. Re-registering the same project preserves that acknowledgment. A task created while the app was closed is marked too once it waits on you or ends; what was already there on the first run is not. What was seen stays in the app's local storage as task, sprint and project ids with fixed-size codes, never task text, bounded to 1000 rows and 200 projects. See [Unseen changes](docs/cortex-workspace/SCREENS.md#responsive-layout).

Workspace task spend shows reported tokens by configured engine and model.
When an adapter supplies only individual token counters, Workspace stores their sum as the prompt total.
Sent task prompts without a valid final token report remain unknown, not zero;
the totals are not a cost estimate. See [token and plan usage](docs/features/token-and-plan-usage/index.md).

Long-running outside commands use one pending-result status while their result is incomplete. This status does not claim that the child process is alive; the recorded command completion, failure or recovery remains authoritative.

The merge card shows the recorded pull request address, and **View PR** (on the card and in the Git menu) opens it in your browser where `/usr/bin/xdg-open` or `/usr/bin/gio` is installed. When a branch and its upstream have diverged, **Pull…** asks whether to merge or rebase the remote commits. **Update from <target>…** merges the target's new commits into a task's own branch when that task has a worktree of its own on another branch and the machine offers the update. See [IDE and Git](docs/cortex-workspace/ide-and-git.md).

Desktop container builds derive their Rust source inputs from the root Cargo workspace membership and preserve `Cargo.lock`; new crates do not require a separate staging allowlist entry. See [local desktop builds](docs/project/packaging.md#local-desktop-debian-builds).

Both dev and release `.deb` packages include the complete Cortex runtime. Debian versions now put an
increasing UTC build stamp before the content hash, with a `z` prefix that sorts above all older hash-only
versions. The embedded runtime identity is unchanged; see
[build ordering and reproducibility](docs/cortex-workspace/platforms.md#debian-build-ordering-and-reproducibility).
Install with `sudo apt install ./cortex-workspace-dev_*.deb` (or the release package), then launch the
application: no checkout, settings clone or `service.env` is required. The package arranges service
startup at login; the desktop starts its own unit in an existing session. Upgrade restarts active user
units best effort, and removal leaves user data intact. Both channels include qualified Codex/Claude
adapters, their locked dependencies and checksum-verified Node 24.14.1 under `/usr/lib/<package>/engines`;
first activation needs neither npm nor an adapter download. Native logins stay in `~/.codex` and
`~/.claude`, never copied. Models still require account access and network; missing login or failed
discovery is shown separately from service connectivity. Installer, systemd and sandbox qualification
limits are in [platforms](docs/cortex-workspace/platforms.md). For disposable testing only, the Dev
binaries also support a [private extracted-package launch](docs/configuration.md#workspace-dev-extracted-package);
it does not install or start the ordinary user unit.

The real task conversation reads durable Cortex messages, plans, tool activity, questions and results.
The current plan stays reachable above the composer, even before a worker starts.
The [Workspace conversation read contract](docs/project/native-incoming-acp.md#workspace-conversation-order)
orders decision cards with the same sequence as messages and tool activity.
Visible conversations can start a tail read when the committed history position
advances. An unchanged position with a confirmed empty question set avoids a
repeat read. A long conversation opens on its latest part: the window reads it from its end (`history.earlier`, at most
four 100-row pages), then automatically reads earlier parts when their boundary is near the visible
area, even while following the latest messages. It skips past pages that add nothing to the display
until there is more to show or the beginning is reached. **Show earlier** remains a fallback (see
[consistency and recovery](docs/cortex-workspace/consistency-and-recovery.md)). Owner messages and the
unsent queue survive reopening. Workers show retained activity and accept owner guidance at their next
successful Cortex tool call; this is not an immediate interrupt. Task Stop records a resumable pause,
distinct from cancelling an engine turn or an individual worker. Task-level and pending worker questions
remain visible but cannot be answered until Resume, including after service restart. Worker waits continue
through a recorded replacement attempt, not a claim of reviving the old engine; access is revalidated on
the new channel. When a command loses its worker session, Resume releases the old wait and the replacement worker receives the recorded command outcome. Stopping one worker still cancels its own wait. An opened worker report is shown whole,
retrieved internally in bounded public pages; one byte-budgeted continuation loads older task activity,
command-control and guidance together, including attachment and delivery details. Check-rerun and
review-comment controls return requests to Cortex, not synthetic passing evidence. See the
[local conversation contract](docs/cortex-workspace/protocol.md).

The task execution slice adds per-task route/access/language choices, linked task worktrees sharing one project store, task-owned diffs, guarded squash/PR actions, real runtime-row purge with space reclamation, project overrides and window-independent automatic queues. Automatic LLM titles remain unavailable. Pre-save MCP listing now uses the existing sandbox with a bounded deadline, and Open logs opens private rotating status events (never raw stderr). Sprint-created tasks inherit their route and target; partial composer-setting failures name what was acknowledged. These additions still require fresh installed-package and native-rendered qualification. See [local task execution](docs/cortex-workspace/local-task-execution.md) for safety refusals, evidence limits and focused checks.

In local Code, opening a file is read-only. On an initialized project, **Edit** can acquire
its file lease while Cortex reads the project store. A conflicting file writer or exclusive
storage maintenance can still block editing. See [storage and recovery](docs/project/storage.md).

Sprints have three run modes. **Manual** starts each ready task yourself. **Hybrid** runs the queue one
task at a time and stops each passing result at Ready to merge, so you confirm each merge. **Automatic**
runs the queue and accepts passing results under the same rules. In the project folder or
a shared sprint worktree it runs one member at a time and can commit verified changes locally.
With a separate worktree per task, independent members can run together within a host resource
budget. Verified results wait at Ready to merge for your integration decision. Automatic also recognizes an external commit of the exact accepted content
on the target branch and finishes without making another commit. Hybrid and Automatic
send repairable results and failed runs with known effects back to the coordinator by themselves. When the queue needs an owner decision, **Open task** opens the conversation
with a pinned card that lists what is asked: you can let the agent fix it once more, authorize Automatic
to finish an eligible version on the named branch (Hybrid: accept it with its recorded checks), or close
the task as is. Closing as is keeps pending files in the project folder and lets the queue proceed once
the execution has settled. Ordinary manual acceptance and integration into another branch keep their
separate finish confirmation. The queue rechecks holds and runs independent work after a cancellation or
archive. Holds that need your action offer a task link or Continue queue and can notify you; they are not
work questions. Sprints saved with the former automatic value open as Hybrid. The blocked-review screens
have fixture-based WebKitGTK coverage. Full live desktop qualification of Automatic remains outstanding.
See [sprint run modes](docs/cortex-workspace/local-task-execution.md#sprint-run-modes).

Task and project ages use recorded timestamps, not refresh time, and elapsed times use whole
seconds/minutes/hours. All work shows unmaterialized sprint planning explicitly. Pending worker questions
reach the task, Inbox and sidebar even while other workers continue. Weekly Claude/Codex limits use the
runtime quota reader, refreshed in the background every five minutes while the app is open by the verified
bundled Claude Code and Codex CLIs (free reads, no model turn); while the window is visible the app reads
each new snapshot shortly after it is due, so a shown value is at most about six minutes old. Claude shows
its general weekly window and its Fable window separately, each Not reported when absent, and every value
shows when it was observed, marked stale after 15 minutes; no five-hour or OpenCode usage is displayed.
Codex weekly display follows the reported 10080-minute duration, whether the provider calls that slot
primary or secondary. Missing duration or expired quota remains unavailable.

Accept and check-rerun commands use the result identity the screen displays, from the delivered machine facts; the raw wire result is used only when no result fact is supplied. Accepted-result labels use the same task-local result number in board and detail views. Automatic finish consent after manual acceptance still uses the saved result version and digest, not that label. Server acceptance still revalidates current evidence. See [local task execution](docs/cortex-workspace/local-task-execution.md).

First activation and background setup are followed by fresh configuration reads. Settings conflicts keep the draft for explicit review and reapplication, while Git Commit uses the visible local message immediately. Sprint planning requires a connected, selectable model before creating planning work. Worktree reset uses the service-reported channel default and never moves existing checkouts. See [local task execution](docs/cortex-workspace/local-task-execution.md).

Before recording a plan, Workspace checks the coordinator's retained project file reads against the current checkout. Sprint planning questions follow project study and the applicable rules. An owner can answer an ordinary question with `/cortex-defer` to pause the task and continue later. [Sprint planning](docs/cortex-workspace/local-task-execution.md#sprint-planning-limits) · [Questions and steering](docs/features/steering-and-questions/index.md)

Workspace invalidations use connection-local SQLite hooks on supported Store writers; they do not install a callback dependency on independent or older SQLite writers. See [storage](docs/project/storage.md#workspace-adapter-tables) for upgrade and inspection behavior.
Live conversation updates can use a committed history position in the native delta to avoid rereading an unchanged conversation. [Native desktop read API](docs/cortex-workspace/protocol.md#native-desktop-read-api)
On supported desktop connections, an open conversation can receive its committed updates over a private stream. [Scoped delivery](docs/cortex-workspace/protocol.md#native-desktop-read-api)
Streamed display fragments are due immediately after an idle gap. During a stream the writer batches fragments for up to 40 ms, with an earlier flush when the batch fills. [Commit durability](docs/project/storage.md#commit-durability)

## Other ACP clients

Paseo is the recommended client, but any ACP stdio client can register
Cortex as a secondary provider. The default entry is the built Rust binary,
with the public runtime root in its environment:

```text
CORTEX_ACP_RUNTIME_ROOT=/absolute/path/to/cortex-orch-acp /absolute/path/to/cortex-orch-acp/target/debug/cortex-acp
```

- **[Zed](docs/features/zed-agent/index.md)** — Custom Agent setup, including
  the exact `settings.json` snippet.
- **[codeg](docs/features/codeg-agent/index.md)** — Custom Agent recipe
  (partly unverified; see that page's status note).

## Configuration

Existing Codex/Claude connections follow newer source-approved adapters already
installed in Cortex's owned engine root at startup and after approved updates.
Accounts, routes and model settings are preserved; unregistered versions never
replace approved ones, and automatic downgrades are forbidden.
See [adapter following and rollback](docs/configuration.md#approved-adapter-following-and-rollback)
for private backups and `CORTEX_ENGINE_FOLLOW=off`.

The [fresh-install preset](docs/configuration.md#fresh-install-owner-default-snapshot)
uses `sonnet` for deep and standard work and places Terra in light only. The dedicated `seven_day_sonnet`
quota window applies to both Sonnet IDs. Routing shows reported usage and model scope, with manual mappings under Advanced quota mappings.
Haiku and Luna are preferred only for investigation and have a high–xhigh light range. Opus and Astra list frontend
design and review, and both can serve deep or flagship work. Claude remains the
frontend-design affinity engine. These are routing preferences, not pins.
The portable coordinator is `claude-agent-acp/opus` at medium effort.
Existing owner settings are unchanged; the preset is not live model qualification.
The **Default preset** card in Settings' User defaults section shows all four preset files. It
can seed missing files without replacing existing settings or saved profiles, or reset
only routing/defaults after confirmation; reset
keeps a private backup of each existing file. The card offers exact differences without changing your settings, and only announces an update when the shipped preset differs from a known baseline. Automatic setup records that baseline when it creates both routing and defaults from the preset. See [Default preset](docs/configuration.md#default-preset).

See the [configuration guide](docs/configuration.md) for connections,
routing policy, MCP server setup, and per-model eligibility. Paseo's Cortex
Settings screen exposes some of this; Cortex's own JSON configuration files
and project SQLite row remain authoritative either way. Cortex also
discovers project skills under `.agents/skills` (Codex) and, through a
guarded symlink, `.claude/skills` (Claude Code) — see
[skill management](docs/features/skill-management/index.md). Sessions that can
read project files receive the startup skill catalogue of their execution checkout from the first prompt.
They use `list_project_skills` for additional catalogue pages, `read_skill` for a published entry, and ask which skill the owner means
when the request is ambiguous (see
[project skills](docs/features/unified-system-prompt/index.md#project-skills)).

## Documentation

- [Project overview](docs/project/index.md) — start here for project-wide pages
- [Feature index](docs/features/index.md) — one page per product feature
- [Packaging, onboarding and diagnostics](docs/project/packaging.md)
- [Orchestration](docs/features/orchestration/index.md) — scheduling, review, verification in depth
- [Roles and delegation](docs/features/roles-and-delegation/index.md) — five worker profiles and competency modules
- [Unified system prompt](docs/features/unified-system-prompt/index.md) — how the single system prompt is assembled, delivered to each engine and role, and changed
- [Routing and fallback](docs/features/routing-and-fallback/index.md)
- [Permissions and execution containment](docs/features/permissions-and-containment/index.md)
- [Storage and recovery](docs/project/storage.md)
- [Routine documentation updates](docs/features/knowledge-routing/index.md#routine-documentation-updates) — the coordinator plans affected updates without waiting for a harvest request
- [Source-backed fact memory](docs/features/knowledge-routing/index.md#source-backed-fact-memory)
- [Execution timing diagnostics](docs/features/observability/index.md#timing-diagnostics)
- [Verification](docs/project/verification.md)

## Development

Task creation no longer asks for a **Release verification** level. For a task
that carries desktop package checks, Workspace shows a **Release verification**
card on machines configured to run them. The result shows gate outcomes bound to the source
digest and the exact archive. When a Rust test fails, the owner can see its
name and open the private diagnostic log for that run. Cargo may identify only
the test executable when a custom harness exits. See
[desktop package qualification](docs/project/verification.md#in-app-desktop-package-qualification).

Contributing to Cortex itself — running the test suite, the isolated dev
Paseo environment, and live qualification — is covered separately from this
end-user install guide:

- [Verification](docs/project/verification.md) — release-readiness checks and [project release discovery](docs/project/verification.md#discovering-project-release-checks)
- [Automated test matrix](docs/project/test-matrix.md) — commands and CI
- [Isolated dev Paseo environment](docs/project/dev-environment.md) — a
  separate `~/.paseo-dev` daemon and disposable project for plugin
  development; it never touches a production Paseo install
- [Conventions](docs/project/conventions.md)

The product is Rust and contains no Python. Use the pinned toolchain (`rust-toolchain.toml`) through `~/.cargo/bin/cargo` under `umask 022`, and these wrappers:

```bash
scripts/cortex-xtask.sh check-generated          # contract, instruction and profile generation checks
scripts/cortex-xtask.sh package stamp            # regenerate the content hash after a payload edit
scripts/cortex-xtask.sh package check            # validate the stamp
scripts/cortex-xtask.sh check-pins               # reviewed dependency pins
scripts/cortex-xtask.sh test-fast                # bounded no-paid cargo, Vitest and Paseo suites
scripts/cortex-xtask.sh test-fast --affected BASE # opt-in: only Rust packages changed since BASE; full suite when unsure
scripts/cortex-paseo-tools.sh acp-smoke          # no-paid startup smoke
```

An exact exit-zero rerun of an unproved inline shell can close its original worker-check failure without counting as a pass. Use a direct check command to prove the result. See [check history](docs/features/orchestration/index.md#check-history-and-current-outcome).

Failed Rust test steps print bounded diagnostic names when Cargo and libtest identify them. A test executable that exits without naming a test is reported as an executable. For final runtime verification of this checkout, use the [bounded suite command groups](docs/project/verification.md#running-the-suite-inside-a-runtime-sandbox) so the verifier can retain a receipt for each group.
The final verifier and program preflight use the host-visible read-only command
profile with the owner's resolved tool path, including NVM when present. The
verifier disables networking and permits writes only through the profile's
existing grants and scratch, including eligible ignored output directories.
Install locked project dependencies before running checks. See the
[verification boundary](docs/features/permissions-and-containment/index.md#access-mode-development-guarded-and-auto).

## Security

See [SECURITY.md](SECURITY.md#attack-surface-review-and-limits) for the current
boundaries and [PRIVACY.md](PRIVACY.md) for data handling. Report vulnerabilities
privately as described in SECURITY.md.

In every access mode, an eligible channel can request `outside_command` for a
specific host operation. Ordinary Auto requests run on the owner's host as the
current user.
In Development and Guarded, the exact argv and working directory are shown in an
owner card and run on the host only after approval. This also applies to
workspace-linked channels, coordinators and read-only roles. The approved command
can read and write with the current user’s operating-system permissions. The
separate file tool `outside_write` requires a writing assignment. Recognized privilege
requests (`sudo`, `pkexec` or `doas`) use this route, too. A sandbox launch
can be retried once through that route only if the supervisor proves the payload
never started. Started or uncertain commands are not replayed. Auto answers an
eligible host decision automatically; Guarded and Development ask you. If an approved host command needs
a sudo password, the desktop or a paired phone shows a "Password for sudo"
card. The password goes to sudo once and is never stored or shown to a model;
Settings, Remote access can turn off phone answers. See [outside commands and
the sudo password prompt](docs/features/permissions-and-containment/index.md#outside-commands-and-the-sudo-password-prompt).

A missing GitHub, Codex or Claude login, or sudo access, can become an owner
action card on the desktop and paired phones ("Sign in to
GitHub", for example). It opens the CLI's own login (`gh auth login`, `codex login`,
`claude auth login`) in the app's project terminal, takes a pasted GitHub token for
`gh auth login --with-token` (sent to that CLI's stdin once, never stored or shown
to a model; from a phone only while "Passwords and tokens from phones" is on), or
checks again; the machine also rechecks every 60 seconds, and once access is there
the task retries the blocked work by itself. You can collapse the card locally or explicitly retry the blocked work. The access card checks sudo without prompting. When an authorized command actually asks for a password, type it into **Password for sudo** and choose **Submit**. Refreshing a pending request keeps the field and its focus. See [owner
actions](SECURITY.md#owner-actions-sign-ins-and-pasted-tokens) and the [owner action
card](docs/cortex-workspace/SCREENS.md#owner-action-card).

## License

[MIT](LICENSE)

Workers can open a verified sprint input by the report ID in their assignment, including when a predecessor task published it.

Codex and Claude discover Cortex tools through `tools_discover`. Engines can issue separate independent read calls in the same turn or group eligible Cortex reads in `read_batch`. Batched images return metadata without failing unrelated reads; call the image's tool directly to receive its content. In a batch, a retained-output page that reaches the inline limit returns a smaller successful page; follow its `next_offset` with the same `large_output_id`. When reading a known sibling referenced by a file, pass its direct checkout-relative path without dot segments. Workers can hand a long foreground command back to the runtime and resume with its terminal receipt. A Command Wait can succeed even when the command times out, is stopped, or exits nonzero. Read the command receipt to see what happened; the wait is not a passing check. With project read access, workers can also wait for an existing external job's status file in their checkout. Cortex observes the producer's status and resumes the worker when the wait ends. See [tool discovery and waits](docs/features/tool-discovery-and-read-batch/index.md).

Workspace restores unsent conversation text on the same device when the same
conversation reopens. A confirmed send clears the submitted version. During a
tab switch, files and uploads stay with their original editor. After relaunch,
reattach files before sending. See [Workspace screens](docs/cortex-workspace/SCREENS.md#unsent-conversation-input).

Local builders can share compiler and package caches on a dedicated filesystem across linked checkouts. See [local build storage](docs/project/packaging.md#local-build-storage).
