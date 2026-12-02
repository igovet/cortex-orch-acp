# Automatic routing, mixed teams, and authorized fallback

> Status: migrated from the former ACP reference. Statements were not re-verified line by line against source in this pass; claims without a source path are unverified until reviewed. The former Python runtime was removed on 2026-11-16: references to its modules and tests were dropped, and statements that cited them describe behavior carried from that implementation that has not been re-verified against the Rust runtime.


> **Current contract:** former built-in name/family/position-based model rules described in historical sections below are removed. Current automatic and coordinator routing requires explicit version-2 owner settings and observed catalog identities. See [settings-only routing](#settings-only-routing).

The additive Rust host now serves the native route menu and plan model-hint
previews and performs settings-based worker selection with retained consent.
Its static legacy consent matrices and preview/dispatch checks are described in
[native incoming ACP](../../project/native-incoming-acp.md#native-routing-and-retained-consent).
They cover request/selection grammar, source-bound effort and root instruction
requirements; they do not qualify live accounts or installed-client cutover.

Workspace's explicit model-list refresh has a
[read-only native prelaunch subset](../../configuration.md#native-prelaunch-catalog-refresh).
With an existing private owner lock and qualified cached projection, an empty
registry, wholly null/empty/relative launch commands, or qualified
[OpenCode pre-probe rejections](../../configuration.md#opencode-pre-probe-rejection)
return failed attempts and the cached catalog without starting an engine or
publishing snapshots. The additional
[launch-capable producer](../../configuration.md#native-launch-capable-catalog-producer)
observes Codex/Claude direct commands, qualified two-argument Codex/Claude installs
and native-account/API-key secret-file connections. It publishes immutable
snapshots under the shared owner lock and revision fences. The exact-hash Codex
2.3.0 bundle is patched and observed natively. Potentially usable OpenCode
installs, unqualified Codex/Claude candidates, unsafe names/roots, missing locks
and unqualified projections refuse the whole request before effects. OS-keyring
API-key launches also refuse: the Rust host has no native OS keyring backend. Qualified
Codex npm installs resolve nested/hoisted dependencies and overlay offline
debug-model efforts after real ACP observation. Their catalog launcher uses the
compiled Rust service as a native Linux shebang interpreter, not a shell or any
other interpreter. Safe legacy artifacts migrate atomically without replay.
Unsupported interpreter paths refuse; unqualified output refuses without replay.
Keyring validation follows the same rule: stale-revision refusals remain native,
and valid requests refuse. The comparisons that earlier covered this paragraph
(62 and 39 and 32 recorded captures of the former Python provider) were frozen
as golden outcomes; the Python provider can no longer be run. Installer/onboarding
requests that were refused before any effect (unsupported or OpenCode
`install_engine`; missing opt-in, invalid revision or name for `onboard_opencode`)
are native. Pinned Codex/Claude installation (Settings **Download engine**) is
native too; so is OpenCode onboarding when no OpenCode binary candidate exists
(owner lock, revision check, then `opencode_not_found`). With a candidate,
OpenCode discovery and onboarding refuse with `config_api_unavailable`, because
the version probe must run in the OpenCode network-less namespace sandbox, which
the Rust host does not provide. This neither completes Settings migration nor
changes route authorization.

The Paseo Routing editor keeps stored pins, automatic memberships, tiers and
preferences when a model is switched off. They are configuration, not proof that
a route is active: disabled references are marked with a warning and cannot be
used under that file's rules. The pin's enabled-model choices omit denied or
not-enabled models; re-enabling restores the choice without reconstructing
preferences. Exact-id text fields remain available for explicit configuration
repair, with the same disabled warning. Adding policy for a disabled identity
requires re-enabling it first. Status describes the file being edited; a
shadowing project or environment file is named separately because routing files
are never merged. These are Settings-only changes, not dispatch policy changes.

The Paseo Routing editor offers cached per-model observed efforts for pins, floors, caps and ordered effort ladders. Unknown models use a marked global fallback; observed default-only models do not. Stored unsupported values are retained visibly, not rewritten. Conflicting connection observations are unknown. See [settings controls](../../configuration.md#manage-settings-in-paseo); dispatch policy and authorization remain unchanged.

Cortex automatically selects worker engine, model, and effort from the runtime's
current model catalog, task tier, work kind, routing policy and each engine's
observed subscription plan usage; how often an engine was chosen before is not
an input. For execution work with selected competencies, complexity sets the starting
automatic tier. Existing role-tier defaults apply when the selection is empty.
[Adaptive worker profiles](../../project/adaptive-profiles.md).
The model may submit a routing recommendation in its plan. A recommendation alone is advisory. An explicit model choice
confirmed from the task's recorded user messages or answers has first priority
on covered exact-route nodes in every tier, including retries and review fixes.
It overrides pins, preferences, usage ranking, automatic membership and role-tier
caps, but never hard owner authorization or engine availability. Refusals are
visible and never silently substitute another model. Effort remains supported
and bounded by the configured per-model policy. `list_route_options` is a
read-only snapshot for coordinators; dispatch validates current eligibility
again. A recorded option with an added comment uses the option label for the
route and effort. The comment remains in the answer, and any refusal recognized
by the routing grammar still applies.

The runtime-created mandatory review node has no plan hint. When a user message
names a model for review or audit ("Ревью делай через sonnet", "за аудит отвечает
Opus"), that model is its hint and routes as an explicit user request, ahead of pins
and preferences (`auto_route.user_purpose_model_request`, applied in
`attempt_routing` to every node without an exact hint, by the
role's purpose: review/audit, design/UI/UX, tests/QA, docs, security, accessibility,
backend, frontend, devops/deploy, debugging, architecture, refactoring, planning). The
newest user sentence naming that purpose decides; a refusal there, or two models for
it, applies nothing. Before this the review node could never get the owner's model,
which then lost to pins (2026-10-22). Without such a request its route comes from:

1. an owner pin for `worker-code-reviewer`, its alias, or `*`;
2. failing that, automatic ranking with the cross-provider review preference.

Automatic review routing (`review_candidates` in
`crates/workspace-service/src/native_routes/policy.rs`, used for every node whose
work kind is `review`) keeps only the models the owner marked `preferred_for:
review` (with their `preferred_when` condition) whenever one is usable: enabled,
automatic, not blocked and not exhausted (below 100 % of its quota, or at 100 % with purchased credits available, see below). A mandatory review keeps its independent reviewer role and change binding when its preferred connection becomes unavailable.

**Purchased credits.** A route at 100 % plan usage stays usable when the provider reports available credits for its connection (today only Codex reports this); with no credits, or an unknown credit state, it is blocked. The provider observation is read once per route decision, for usage and credits together, and only when a matching quota-limit event needs the credits or the usage reaches the decision. A quota-limit event (`provider_quota_limited`, `engine_quota_exhausted`) is superseded only by credits observed after it. Every other unexpired hold on the route (expired login, rate limit, outage) still blocks, and the route menu and automatic routing use the same hold decision.

**Availability failover.** When every otherwise eligible preferred route has an observed outage, an exhausted quota, a provider hold or a confirmed expired login, automatic routing can select another enabled model on an authorized connection. Mandatory reviews apply the normal independence ranking to this fallback pool. Quality failures, hard denials and unsupported efforts do not open this pool. It must sit in the target tier; only when the target
tier has none, one adjacent tier is allowed (flagship: deep; deep: standard;
standard: deep, then light; light: standard), and a flagship-configured model
never substitutes for a lower target. The audit records it as
`availability_failover`, with target and fallback tiers and the unavailable
listed routes, separate from escalation. If none qualifies, routing waits.

The wildcard `*` pin does not bypass the work-kind list on either the normal or
the escalated rung, nor for mandatory review and consultation; an off-kind `*`
pin is ignored and selection proceeds from the listed models. When no model
lists the work kind, the pin applies as before. Exact-role or alias pins, explicit user model requests
and applicable `AGENTS.md`/`CLAUDE.md` grants remain explicit exceptions.
Coordinator alternate selection is unchanged. The consultant has its own work kind,
`consultation` (Settings label "Senior consultation"), used by no other role. It is
routed only to models listed for `consultation`; while no model lists it, the
consultant keeps using the `design` list so existing settings still work (Settings
shows "uses Design list until set"). Without a listed model no consultation
starts, and no availability substitute applies. Among the kept
models, independence from the reviewed work's authors (the routes of the
revision's execution nodes, each with the number of files its sessions recorded
changing) applies in this order: a model different from every author
(`different_from_all_authors`); else a model different from the dominant author,
the node with the most changed files (ties: the first in plan order), preferring
another engine than that author's (`different_from_dominant_author`); else the
authors' own review model in a fresh session (`same_model_fresh_session`, also
recorded as the review independence `mode`). A rerun after an incomplete review
prefers a model no earlier review of the revision used. Quota and usage still
decide among equally good candidates. Review effort targets `high` (`xhigh` for
high-complexity work, one step more per rerun), always within the model's floor
and maximum; plan nodes carry no effort hint. The rule, the authors, the dominant
author, the kept routes and the effort target are recorded under
`decision.review_route` on `NATIVE_ROUTE_SELECTED`, and the worker page shows why
the reviewer got its model. A hinted model that review routing set aside reads
`ignored:owner_preferred` or `ignored:review_independence`.

An unscoped statement that only one model may do the work ("this work only by
Opus", "делать ТОЛЬКО opus") is the owner's pin for the whole task: it applies to
every stage, the mandatory independent review, audits and the consultant included,
and is recorded as `user_model_request` (the pin wins over review independence).
When the pinned route is temporarily unavailable the attempt waits for it; it is
never routed elsewhere and the owner is not asked. A statement that names a work
purpose ("Opus for design") keeps covering only that purpose.

For a policy-only guarantee across the workload, the owner pins the reviewer
role to the selected route. A recorded purpose-scoped request can also select
that reviewer at dispatch, but this preflight does not read task sources.
Review fixes inherit the planned node's hint, so they stay covered.

A selected option requesting a recheck through a model is a model choice too:
`recheck` and request-form Russian `перепроверить`/`перепроверь` are work verbs.
The option parser accepts analysis, history, list, commit and change nouns as
work objects after a work verb, without treating them as role purposes. For
example, "Перепроверить список изменений через Opus" grants the exact planned
explorer hint; it does not choose a model for every audit. The existing means
or exclusive-marker checks remain: a model's own commit list, past-work
descriptions, a negation, an unselected option or an ambiguous multi-model choice
grants nothing.

### Project instruction model requirements

A model requirement written in the project root's own instruction file counts as
the owner's request for the purpose it names, with the same precedence as a
recorded user model request: ahead of the coordinator's hint, pins, owner
preferred models, usage ranking and automatic tiers, and still below hard owner
deny/provider authorization, unconfigured identities, engine unavailability and
exhausted quota, which refuse visibly (`user_requested_route_unavailable`)
without substitution (`auto_route.project_instruction_model_request` and
`auto_route.project_instruction_route`, applied in
`attempt_routing` and the plan preview).
The runtime-created mandatory reviewer has no plan hint, but receives this same
requirement. It overrides the opposite-provider review preference too. The live
adapter resolves it at engine-open time, before capacity reservation or engine
manager creation (the runtime
and `_resolve_runtime_route`); an unavailable required model refuses rather than
starting a different reviewer and relying on it to request replanning.

- **Sources.** Only `AGENTS.md` and `CLAUDE.md` at the project root, the files the
  runtime already hands workers as project rules: regular, non-symlink UTF-8
  files, read to the same 64 000-character bound. Nested copies, README files,
  reports, tool output and coordinator `model_reason` never count.
- **Only the owner's version counts.** A task's own writing workers can edit these
  files, and a model-authored edit is never consent. A file therefore counts only
  when its inode change time and modification time both precede the task's
  creation and it does not change while it is read
  (`auto_route._project_instruction_texts`). A file created, edited, replaced,
  renamed, linked or re-permissioned after the task started grants nothing for
  that task; it is skipped, never partly read. No unprivileged process can set
  the change time back. An owner edit made during a task takes effect from the
  next task. The lapse is visible: when the changed file, as it reads now,
  requires a model for the node's role, the dispatch decision and the plan
  preview item carry `project_instruction: {status: changed_during_task, path,
  line, route}` (the preview adds a `project_instruction_note`), and the route
  follows ordinary ranking (`auto_route.project_instruction_change`). Edits already in the file when a task starts, including uncommitted
  edits left by an earlier task's workers, count as the owner's, so review
  changes to these files.
- **Grammar.** Each rule sentence is read with the user request grammar
  (`requests_family`, `assigns_family`); Markdown emphasis around a model name
  is ignored. A passive requirement is a request in messages and files alike:
  "All audits and re-audits must be owned and performed by **Claude Opus**",
  "Reviews should be done by Sonnet", "Аудит должен проводить Opus". A statement
  ("The previous audit was performed by Opus"), a refusal ("Audits must not be
  performed by Opus") or a question ("Does the audit have to be performed by
  Opus?", "Почему аудит должен проводить Opus?") is not. A question is a sentence
  ending in `?`, one opened by an auxiliary before the role (do, does, did, must,
  should, shall, has, have, need) or one holding a question word (why, whether,
  почему, разве, ли, зачем, неужели). A request verb after a requirement modal is a
  requirement too ("All audits and reviews must use codex-acp/gpt-6.1-sol",
  "Reviews have to use Sol", "Аудит должен использовать Sol"), and the same
  question rule applies to it in messages and files alike: "Do reviews have to
  use Sol?", "Reviews must use Sol?" and "Почему аудит должен использовать
  Sol?" request nothing (`auto_route._requirement_question`); a polite request
  without such a modal ("Could you run the review on Sol?") still asks.
- **Sentence boundaries.** A period ends a sentence only before whitespace, the
  end of the text, a closing quote or bracket, or a closing Markdown emphasis
  marker (`**Use Opus for the review.** Never use Sonnet.`), never inside a token: the dots
  in `codex-acp/gpt-6.1-sol`, `AGENTS.md` or `1.0.0` keep the sentence whole
  (`auto_route._SENTENCE_END`). An exact `engine/model` identity, the same
  identity in backticks or a unique bare model ID such as `gpt-6.1-sol` is
  therefore read in its own sentence, in rule files, user messages and chosen
  question options alike; "Use Opus. Then review." is still two sentences.
- **Scope.** A sentence covers only the roles whose purpose it names, using the
  same purpose map as purpose-scoped user requests: "All audits must be performed
  by Opus" covers the security, accessibility and code-review roles (including the
  runtime's mandatory review), never implementers, writers or debuggers. A
  sentence naming no role purpose ("Use only Opus for prompt/skill work") grants
  nothing. Within a sentence a model covers only its own work: the subject a
  passive or assignment construction gives it, or the phrases before and after a
  requested model, each bounded by the neighbouring model mention or a clause
  break (`auto_route._request_scopes`, `auto_route._purpose_request`). "Run all
  audits on Opus before deploying" and "Проведи ревью на Opus и обнови
  документацию" cover the review roles. A phrase between two models counts for
  both unless it plainly belongs to one: it opens with "for"/"для" after the
  earlier model, or ends in a means word ("on", "через", "with", "by") before the
  later one. "Implementation must be performed by Sonnet and reviewed by Opus"
  and "Use Sonnet for implementation and Opus for reviews" never give the review
  roles Sonnet. Purpose-scoped user requests are scoped the same way.
- **Alternatives demand none.** A model listed with another enabled model ("or",
  "или", "либо", a comma, "/" or "и/или" between the mentions, where "or" may
  repeat the preposition: "Audits must be performed by Opus or Sonnet", "…by
  Opus or by Sonnet", "…by Opus/Sonnet", "Аудит должен проводить Opus или
  Sonnet", "Аудит делай на Opus или на Sonnet", "Opus, Sonnet or Sol", "Run the
  review on Opus or Sonnet") permits a choice among them: it is
  no file requirement and no purpose-scoped request for any of them, and a
  passive or responsibility construction listing them is no request at all, so
  ordinary routing chooses (`auto_route._listed_with_alternatives`). A plain
  request verb before the list ("Use Opus or Sonnet") still confirms a
  coordinator hint naming one of the listed models exactly.
- **Prohibitions exclude.** A sentence refusing the model for that purpose, or for
  no named purpose ("Opus is prohibited for audits", "Never use Opus"), excludes
  it; two models required for one purpose grant neither. A model name that only
  qualifies a work noun under another verb ("never relabel another model's work as
  an Opus audit") names a work product and is not a refusal; "Don't run an Opus
  review" and "Opus reviews are prohibited" still are.
- **The owner's own words outrank the file.** A recorded user request for the
  node's exact hint, a purpose request naming another model for that purpose, or
  a newer user message refusing the file's model wins (when the node's hint
  names that model, recorded as `user_model_request.status: revoked_by_user`
  with the file's source reference). Imported chat history neither grants nor
  revokes, so it never hides the file, nor an older direct refusal or purpose
  request that outranks the file.
- **Provenance.** Dispatch records `decided_by` and `basis` `project_instruction`,
  a `project_instruction` object with the file `path`, `line` and the matched
  label (plus `superseded_hint` when the coordinator hinted another route), and
  `user_model_request` with `source: project_instruction` and `status: honoured`.
  The route keeps the `auto:user_request` basis, so an engine-failure fallback
  never substitutes another model. The plan preview reports
  `preview_status: pending_dispatch:project_instruction` with the route, path and
  line, and a note when the hint differs. Worker cards read `by project rules`.

Before this, the requirement reached routing only through the coordinator's
hint: a re-audit hinted to Opus with a reason quoting `AGENTS.md` ran on Sonnet
because owner preferred models for review outranked an unconfirmed hint
(`ignored:owner_preferred`), and the passive rule sentence did not match the
request grammar either (observed 2026-10-23). Later the same day a committed
rule naming a dotted identity, `All audits and reviews must use
codex-acp/gpt-6.1-sol.`, still granted nothing and the mandatory reviewer ran
on another model: the period inside `gpt-6.1-sol` split the rule into fragments
that named no model. Labels without dots (Sol, Luna) were unaffected.
The former dev-wrapper `route-preflight` (removed on 2026-11-16 without replacement) read only
the dev profile's routing policy and refused for the following policy mismatches, which
a requested run must still check by hand against the owner-selected settings
before it starts:

- `review_route_not_pinned`: no pin applies to the reviewer;
- `review_route_pin_mismatch` or `review_effort_mismatch`: the applicable pin
  names another route or effort;
- `route_denied_by_owner_policy`, `route_provider_not_allowed` or
  `route_policy_missing`: owner policy would refuse the route;
- `selected_effort_conflicts_with_policy`: execution or reviewer effort is
  outside configured policy even when the pin text matches.

The check never refreshed quota or connection data, never granted consent and never
wrote. Availability, quota and a task's ceiling are checked again at dispatch.

### Coordinator effort defaults

The coordinator effort picker never offers an engine-default sentinel. Without
an explicit choice, the coordinator uses the effort from machine Settings or
Medium, narrowed to the closest level the selected model reports. Models with
no concrete effort selector receive no effort parameter. This does not change
automatic worker routing or explicit worker-effort policy.

### Coordinator models and per-tier effort ranges

The routing profile names the models that may coordinate in its own list,
`coordinator_models`, apart from the worker tiers. Each entry is
`{"engine": ..., "model": ..., "tiers": {<category>: {"min": effort, "max": effort}}}`:
the categories are the tier names `flagship` (shown as Frontier), `deep`,
`standard` and `light`, each with an inclusive effort range from `low`..`max`
(`min` not above `max`). For example:

```json
"coordinator_models": [
  {"engine": "claude-agent-acp", "model": "opus",
   "tiers": {"flagship": {"min": "low", "max": "high"}}},
  {"engine": "codex-acp", "model": "gpt-6.2-sol",
   "tiers": {"deep": {"min": "xhigh", "max": "xhigh"},
             "standard": {"min": "high", "max": "xhigh"},
             "light": {"min": "medium", "max": "xhigh"}}}
]
```

When the list is present, only an enabled, non-denied model listed there may
be the coordinator: the Settings default, a task's or sprint's own choice, a
coordinator pinned at task start, the no-stop alternate coordinator, the
composer's route bar and the incoming ACP model picker all use that set. A
model outside it is refused (`portable_coordinator_unavailable` for the
default, `native_task_route_unavailable` for a task or pinned route), never
substituted. The worker tiers and their `tier_efforts` do not change the
coordinator; they apply to workers only.

The coordinator's efforts are the union of its listed ranges, among the
levels its route offers. A range one of whose bounds the route does not offer
contributes nothing (the same `model_effort_policy_unsupported` rule as worker
ranges), so a model whose every range is unsupported cannot coordinate. A
saved, inherited or task effort outside the union moves to the nearest
allowed level (the lower on a tie): the Settings default Medium becomes Xhigh
for a model listed only on Deep at Xhigh. Only a level the route offers is
moved: an effort the model does not support at all is refused
(`unsupported_dependent_setting`), never substituted. A listed model whose
route offers no effort setting may still coordinate, with no effort to
constrain.

Settings › Orchestration › **Coordinator models** (right after Defaults)
edits the list: add a switched-on model, tick its categories, set the lowest
and highest effort of each, remove it. The Defaults page shows the list under
Coordinator with a link to it. Settings refuses to save an empty list, a
model without a category, or an inverted or unknown range, and the runtime
refuses an invalid file with `invalid_routing_overrides`. A profile stores
the list with its routing section, so switching profiles switches it. Other
management clients (the Paseo settings panel) keep `coordinator_models` as a
key they preserve but do not edit.

A profile written before the list (no `coordinator_models` key) keeps the
older rule: once any engine places a model in a worker tier, only an enabled,
non-denied model with at least one tier may coordinate, at the union of its
worker tier ranges (`tier_efforts`, or the floor-to-maximum levels of tiers
without a range). A profile that places no model at all leaves the
coordinator unconstrained. Settings offers **Start the list**, which seeds
the list from what the worker tiers allow now, for review before saving.

Each worker model's policy may carry `tier_efforts`, an effort range per tier
it is placed in, for example `{"deep": {"min": "high", "max": "xhigh"},
"standard": {"min": "medium", "max": "xhigh"}}`. On that tier the range
replaces `effort_floor`, `max_effort` and the light-only `max` rule; tiers
without a range keep the legacy floor and maximum. Both bounds must be levels
the route offers, otherwise the route is refused with
`model_effort_policy_unsupported`. Automatic worker routing takes the tier
target (light low, standard medium, deep and flagship high) moved into the
range, the lower level on a tie. Settings validates ranges as it saves (`min`
not above `max`, only placed tiers) and the runtime refuses an invalid file
with `invalid_routing_overrides`.

### Sprint task routes

A sprint plan item may carry `complexity` (`low`, `normal` or `high`;
omitted means normal), advertised in the `sprint_plan_submit` schema. When the
owner chose no sprint model, creating the tasks from the plan picks each
task's coordinator route in the runtime, never the model: complexity names a
category (low: light then standard; normal: standard, deep, light; high:
flagship (Frontier), then deep when no Frontier model is usable). The models
of that category come from `coordinator_models` (a profile without the list:
the worker tiers). They are ranked by the same provider usage the worker
ranking reads. A known usage reading below 95% comes first, lowest first,
then unknown usage, then usable routes at 95% or more. Equal readings follow
the coordinator list's order. Exhausted routes are skipped. The effort is the
category target (light low, standard medium, deep and Frontier high) moved
into that model's range for the category.
The task's draft settings receive the exact route id and effort, together
with the sprint's mode and language, and the task record keeps
`sprintRoute` (`routeId`, engine, model, tier, effort, complexity and used
percent) for the board and plan views. An owner-chosen sprint model applies to
every task instead. The new-sprint form always sends the model of the planning
conversation; it is the sprint model for the tasks only when the owner picked a
model there or later in the sprint's route bar (the sprint records
`taskRoute: "sprint"`). Otherwise the form records `taskRoute: "automatic"` and
each task gets its route by complexity. A sprint saved without `taskRoute`
keeps the earlier rule (any saved model is the sprint model). When no listed model of those categories is usable, the
task starts on the owner's default coordinator with the sprint's access mode
and language. The choice reads the usage
known when the tasks are created; it does not refresh quota or reserve
capacity.


### Explicit effort preservation

A covered exact-model request can also select an exact effort in that **same
retained user message or answer**: `Use engine/model:medium`,
`Use engine/model/medium`, or `Use engine/model at medium effort throughout`.
A uniquely enabled bare model id also works. Only adjacent effort syntax is
recognized; unrelated adjectives, report text, plan reasons and an editor-only
thinking selection do not become worker-effort consent. A newer model request
replaces the earlier selection; a newer model refusal revokes it. Conflicting
efforts for the same model in one source refuse as ambiguous. State one exact
model-and-effort selection rather than relying on distant prose.

`user_model_request` binds the effort to the existing
`source_ref`; no plan effort field is needed. `choose` preserves it within
observed support and the configured model policy, including quality retries,
infrastructure retries and review fixes. Deep-tier `high` is an automatic
default, not a minimum floor. A model whose explicit floor is `medium` may run
at `medium` even when placed in deep/standard tiers. The runtime does not lower
floors or alter owner policy to satisfy a request.

Policy/support conflicts raise `user_requested_effort_unavailable` before
worker launch. Explicit owner effort pins likewise raise
`pinned_effort_unavailable` rather than clamp; a model-only pin retains its
automatic effort calculation. Saved automatic settings without an explicit
selection keep their existing supported-effort narrowing. A planned-node request
does not by itself cover mandatory review: review needs a recorded purpose-scoped
model-and-effort request or a matching owner effort pin. Otherwise it uses its
own owner pin/ranking.

At dispatch, the audit distinguishes `effort_source=user_request`, `pin` and
`auto_route`. Auth replacement preserves exact-effort strictness. After
session creation/model selection, missing live support or a configuration
mismatch stops the worker before any prompt instead of narrowing the explicit
effort. The native `worker_configuration_confirmed` event and recovery capsule
remain bound to that exact assignment/attempt/session. An audit or coordinator
confirmation alone never proves a specialist's actual effort.

The read-only stage preflight now checks execution and reviewer effort against
policy, refusing `selected_effort_conflicts_with_policy` even when the reviewer
pin text matches the requested route. It does **not** inspect live engine
support, grant a user request, configure a coordinator, or prove specialist
readiness. Check exact native confirmations at each stage; see
[removed qualification tooling](../../project/dev-environment.md#removed-python-era-qualification-tooling).

Critical roles require qualified instruction delivery for the exact engine
version. Dispatch excludes unregistered Claude versions before engine launch.
A non-retryable `instruction_delivery_unqualified` failure is retained as route
unavailability and fences that task's engine/version across models and
connections, rather than escalating to a different model on the same unusable
adapter. An updated qualified version does not inherit the refusal. Existing
authorization, pins and user-requested identities still apply; an unavailable
pin is refused, not substituted. See [exact Claude support](../claude-engine/index.md#previous-support-0880-2026-10-08). The owner-requested Desktop run on 0.88.0 (2026-10-08) is bounded evidence, not clean qualification: Desktop evidence.

This automatic worker selection is separate from configured coordinator routes
and from the explicitly authorized fallback path described below. Legacy
mixed-team route profiles and fallback checks remain documented here for
assignments that use them.

User **owner profiles** are distinct from the per-revision `RouteProfile`
below. The owner-only `$XDG_CONFIG_HOME/cortex/routing-profiles.json` (format
2) snapshots the eight managed user-routing keys plus user defaults and owner
ceiling, MCP usage policy, and connection concurrency limits. It excludes
project routing/ceilings, MCP `command`/`args`/`env` installation definitions,
and connection credentials. Saves are explicit: save to the selected profile
or create a new one; ordinary settings writes do not automatically update a
profile. Activation materializes the snapshot into the existing user backing
files, with journaled recovery. States are `none`, `in_sync`, `modified`,
`interrupted` and `unavailable`; modified activation requires an explicit
discard choice or saving first. Format-1 routing-only profiles migrate on
first mutation with a private verified backup and remain partial until saved
as a full snapshot. First-run seeding creates one applied `default` profile only
when the profiles file is absent and working routing/defaults/MCP policy matches
the bundled preset. Its MCP definitions start disabled and use example paths;
existing settings and saved profiles are never replaced or renamed. See
[Default preset](../../configuration.md#default-preset).

The runtime routing loader still uses first-existing-file precedence:
project, `$CORTEX_ROUTING`, then user. Thus project/environment routing
shadows an activated user profile; activation does not override precedence or
change an already-open worker route. Owner model preferences (`preferred_for`)
rank within an eligible tier ahead of unconfirmed plan hints, plan-usage heuristics and retry diversification,
but grant no route: pins, deny, automatic membership, providers, tier,
availability and quota rules remain controlling. Preferences cannot promote
a model into a different tier. See [configuration](../../configuration.md#user-routing-profiles).

The install snapshot uses the portable `claude-agent-acp/opus` coordinator at
medium effort and explicitly denies `opencode/*`. Sonnet (`sonnet`) and Sol
are standard and deep candidates; Terra is light only; Opus and Astra are deep
and flagship. Haiku and Luna are light-only and preferred for investigation,
with no standard-testing stretch. The `seven_day_sonnet` window maps to
both Sonnet IDs, including the optional standard/light candidate `claude-sonnet-5`. Codex selection and Settings compare the account read with native and private rollouts and use the newest observation per window.
Opus and Astra list frontend design implementation and review, without a
written condition. Frontend-design routing uses the structured preference on
the affinity engine. Standard-tier plain design or
frontend work cannot select Opus or Astra at that tier, even with an exact hint.
Sol's listed preferences, including testing, debugging and writing,
are unconditional. Provider, eligibility and quota rules still apply.
See [affinity-bound frontend design](#affinity-bound-frontend-design) and the
[fresh-install snapshot](../../configuration.md#fresh-install-owner-default-snapshot).

## Affinity-bound frontend design

`implementation_frontend_design` is affinity-bound in `auto_route`.
Initial attempts, quality retries, escalations and review fixes use the inherited
work kind and only the effective affinity engine (Claude in the current preset).
On that engine, eligible `preferred_for` routes remain preferred independently of
`preferred_when`, exact coordinator hints and retry diversification. Selection
searches configured eligible fallback tiers for preferred routes before accepting
a non-preferred model in a higher tier; it never invents tier membership.
The current preset has no standard-tier frontend-design preference: Opus serves
only `deep` and `flagship`. When Opus is eligible and not passed over by the
quota rule below, even an initial node classified as `light` or `standard`
selects it at `deep` through the configured fallback order (light → standard →
deep or standard → deep → light, respectively). This promotes the serving tier
without waiting for a quality retry; it does not give Opus standard-tier membership.

Opus is the preset's sole Claude frontend-design preference; Astra lists that
kind on Codex. If it is unconfigured,
unavailable, automatically excluded, outside the task ceiling or exhausted,
fallback first tries another eligible route on the same affinity engine
(Claude in the preset). Only when that engine has no authorized, available,
non-exhausted route at all -- unconfigured, denied, excluded by `providers`,
not auto-selected, outside the task ceiling, or every route unavailable --
does selection widen to the normal cross-engine candidates (Sol/Astra on Codex
in the preset), on quality retries, escalations and review fixes alike.
While the affinity engine has even one eligible route, a different engine is
never chosen. The existing hot-and-meaningfully-worse quota exception operates
within whichever pool (same-engine, or the cross-engine fallback) is active.
Rank version 12 records this as `affinity.cross_engine_fallback`. Only when no
eligible route exists anywhere, or the affinity is explicitly configured
neutral, does a `no_available_route` refusal occur, even when no worker
catalog entries exist; Cortex does not inherit the coordinator route instead.
A conflicting cross-engine role pin is refused as `pinned_route_unavailable`,
not replaced. Same-engine pins remain strict.

Confirmed explicit user model requests still precede this automatic restriction.
Hard authorization, deny/providers, automatic membership, tier/effort policy,
observed availability and quota exhaustion remain controlling in their existing
paths, in whichever engine pool selection currently considers. This is a
work-kind rule using settings-defined identities, not model-name inference or
new permission. Rank version 12 records `affinity.required: true` for the
constrained automatic decision, plus `affinity.cross_engine_fallback` (`true`
only when no affinity-engine route was eligible at all). Other work kinds
retain soft affinity and ordinary conditional-hint/retry rules.

## Current preset

The installation preset copies the owner's production `default` profile
routing (models, tiers, effort floors and maximums, worker tier ranges,
preferences and quota windows) and adds the owner's coordinator models
(`coordinator_models`):

| Coordinator model | Categories and effort ranges |
| --- | --- |
| Claude `opus` (Opus 5.5) | Flagship high → xhigh; Deep medium → high; Standard medium; Light low |
| Codex `gpt-6.2-astra` (Astra 6.2) | Flagship high → xhigh; Deep medium → high; Standard medium; Light low |

Worker ranges are separate: Sonnet and Sol use high–xhigh for deep and
medium–xhigh for standard; Opus and Astra use high–xhigh for flagship and
medium–xhigh for deep. Haiku and Luna use high–xhigh for light, Terra uses
medium–xhigh for light, and disabled Fable has no per-tier range.
The coordinator default is `claude-agent-acp/opus` at medium effort. The full table is in
[configuration](../../configuration.md#fresh-install-owner-default-snapshot).
Existing installations keep their own files; **Reset to default preset**
adopts the preset explicitly, with private backups.

### Haiku 5.5 and Luna

The installation preset enables `claude-agent-acp/haiku` with the same worker
policy as `codex-acp/gpt-6-luna`: light tier only, no `also_standard_for`,
and investigation as their only preferred work kind. Both keep the
high/xhigh/max ladder and global max ceiling, while their light range is
high–xhigh. Haiku's exact quota label is `seven_day_haiku`.
This alias is observed as Haiku 5.5 only in the independently inspected
SDK 0.3.293 refresh; upstream adapter 0.87.0's SDK 0.3.287 resolves it to
Haiku 4.5. See [catalog/effort evidence](../claude-engine/index.md#haiku-55-catalog-and-effort-evidence).

The versioned `claude-haiku-4-5-20251001` ID is not in the preset's enabled
list. Enabling the bare `haiku` alias does not enable other Haiku IDs.
Existing installations do not acquire the preset by runtime overlay;
observed catalog support and all hard authorization checks still apply.
No-prompt ACP configuration success does not establish paid model execution.

## Route profile: the authorized route set

`RouteProfile` (persisted per configuration revision
in the new `configuration_route_extras` table — see
`insert_route_extras_tx`, written in the same transaction as
the runtime's own revision
insert) is one of:

- **Default (single-route inheritance)** — `RouteProfile()`
  (`role_routes=None`). For explicit profile resolution and fallback, each
  role inherits the revision's own route unless the task proposes a different
  profile. Runtime automatic worker routing uses its separately audited
  `auto`/`auto:pin`/`auto:user_request` basis and settings-eligible observed
  candidates narrowed by the task ceiling before opening a worker session.
- **Explicit mixed-team profile** — `RouteProfile(role_routes={role:
  {route_id, ...}})`. A role present in the mapping is authorized only for
  its own listed route ids; a named specialist *absent* from the mapping is
  denied. Only the generic `worker`/`coordinator` buckets inherit the
  coordinator route when absent; an empty set
  for a role means that role may never be dispatched at all.

`allowed_routes_for_role` additionally narrows
whatever the profile grants by the effective `PolicyCeiling.allowed_routes`
at the same layer — a profile can name a route the ceiling has since
tightened away, but it is never actually authorized. `propose()` itself
also rejects, atomically, any profile that names a route outside the
ceiling being written.

`resolve_worker` is the
authoritative role→route resolver: an `explicit_override` is only ever
accepted when the override's route id is a member of the active
revision's own stored route profile (narrowed by ceiling) — never a bare
"is alternates allowed" boolean.

## Per-attempt audit

Every attempt — coordinator, worker, or fallback — that
the runtime actually opens
is durably audited in the new `attempt_route_audit` table
(`record_attempt_audit`, called from `open`'s own
`_record_route_audit`) with: `engine`, `connection_id`, `model` (the
route's real model string — `configuration_route_extras.route_model`,
never derivable from the opaque `route_id` fingerprint alone), a stable
`params_fingerprint` (`fingerprint_params`, a
sha256 over the sorted effort/mode/model-config/summarizer/other
parameters), the `config_revision_id` this attempt used, a
`decision` (`'authorized'` or `'fallback'`) plus a small JSON detail, and
— only for a fallback attempt — `predecessor_attempt_id`, the attempt it
replaces. Rows are append-only (`attempt_route_audit_no_update`/
`_no_delete` triggers; deleted only via the existing task-retention path,
see `cleanup.finish_deletions`). `list_audit_for_task`/
`list_audit_for_attempt` are the read side; a future capsule/audit-read
surface is the natural next consumer — not added here to
stay within their own scope.

The audited `model` column stays the routing id/alias (`opus[1m]`,
`default`, `gpt-5.6-luna`, ...) — it is the value pin/deny and every other
routing decision key on, and it is never replaced. Alongside it,
`_record_route_audit` calls the new
`live_adapters._resolve_route_model_name(connection_id, model, environ)`,
which reads this connection's latest cached catalog snapshot
 and resolves the identical
real, engine-observed display name `presented_entries`
would show for a fresh `session/new` (`presented_model_name`:
the engine's own named `configOptions` entry, `default`'s own resolved
description, or a deterministically decodable versioned id such as
`claude-opus-5-5[1m]` → `Opus 5.5 (1M)`). When resolved, it is written into
the audit's own `detail["model_name"]`; every display reader
(`_delegation_route_label` for worker cards/ACP
titles, and Paseo's `worker-history.ts`/`worker-display.ts` for the
worker detail panel) prefers this resolved name over the bare id and,
when it is absent (no cached snapshot, no matching entry, or no evidence
beyond the alias itself), shows the routing id explicitly marked as an
alias (`opus[1m] (alias)`) rather than presenting it as though it were the
concrete model. Never a guessed version string.

On the native runtime (`crates/workspace-service`), a worker's route is
selected per dispatch and recorded as `NATIVE_ROUTE_SELECTED` before its session
starts (`native_runtime.rs`). The session is then launched on that route's engine
and configured with its model and parameters. Each `configure` reply must echo the
exact value sent, or the start fails. Once configuration succeeds,
`NATIVE_SESSION_CONFIGURED` records the engine, model and parameters
(`native_sessions.rs`). The desktop's worker route is read only from that
record of the worker's own channel (`worker_route` in `native_owner_controls.rs`).
A worker therefore never displays the coordinator's model, and a worker without
the record shows an unconfirmed route, not a stand-in.

## Pre-dispatch enforcement

ACP selections propagate owner/project ceilings into the selected and active
task revision and keep prior task narrowing across route/effort changes.
Automatic selection first filters observed candidates by route, connection and
provider-recipient ceilings and any explicit role profile. With no explicit
profile, settings-authorized mixed-engine workers/reviewers remain valid within
the ceiling; default single-route inheritance is not applied to reject all
automatic alternates. A pinned route outside that intersection refuses rather
than falling back. The actual choice carries its exact observed route ID and
must still match one current connection/engine/model identity before capacity
reservation. Missing/stale/unmatched/ambiguous automatic identities refuse with
`automatic_route_identity_unavailable`; a missing or mismatched task revision
refuses with `dispatch_configuration_unavailable`. No coordinator-proxy check
authorizes an automatic alternate. Empty allowlists grant nothing; null/absent
sets do not restrict their layer. Automated coverage is not live qualification.

`EngineSessionManagerAdapter.open` calls `_authorize_dispatch` (via
`authorize_dispatch`) **before** `_reserve_capacity_
blocking` (the atomic per-connection concurrency gate) and before
any engine process is launched. It refuses, with a concrete
`PortableError.code`, before any allocation/dispatch:

- `role_route_not_authorized` — the role's resolved route is not a member
  of its authorized set (see above).
- `unsupported_dependent_setting` — when a `CatalogEntry` is supplied (the
  ordinary configuration-propose path already validates this once; `open`
  itself only re-validates when a caller explicitly asks it to), the
  route does not support the requested effort/mode/model-config/summarizer
  bundle.
- `attempt_budget_exhausted` — `PolicyCeiling.limits['attempts']`, when
  tracked, has already been reached for the assignment
  (`count_task_attempts`, counted from the audit table
  itself — every past attempt, authorized or fallback, counts).

the runtime atomically enforces a four-worker cap per chat
session (the ACP session and task it drives), counting reservations across all
engines and connections. The connection's `max_concurrent_sessions` limit
(default 4, configurable from 1 through 64) can further restrict that session's
workers on that connection; it cannot raise the session cap or combine capacity
across sessions. Coordinator reservations are recorded but never limited: any
number of chat sessions' coordinators run at once on one connection, and they
never take a worker slot. When capacity is full, a worker waits; the scheduler leaves excess
ready nodes `pending` instead of claiming them as running.
Only `PolicyCeiling.limits['attempts']` is enforced anywhere in the runtime
(both pre-dispatch, via `authorize_dispatch`, and pre-fallback, via
`authorize_fallback` — a fallback attempt is still an attempt, counted by
the same `count_task_attempts`). The `calls` and `tokens`
dimensions exist on `PolicyCeiling.limits` but are **not metered by
anything in this codebase**: no counter anywhere increments them, so a
ceiling naming them has no enforceable effect today. This is a precise,
intentional gap, not a silent no-op disguised as coverage. The
summarizer/budget tracking (`token_budget`/`budget_store`) is a
different, session-scoped context-window accounting mechanism, not a
per-task dispatch/call counter, and is never conflated with these two
ceiling dimensions. Introducing a real `calls`/`tokens` counter (and wiring
it into both authorization functions the same way `attempts` is wired) is
future work.

## Authorized fallback

`authorize_fallback` is the single fallback gate.
It refuses, before anything is dispatched or reconciled:

- **Hard denylist** — `cancellation`/`refusal`/`authorization_loss`/
  `provider_restriction`
  can never trigger fallback, regardless of any policy.
- **Unknown failure class** — only `engine_failure` and
  `capacity_unavailable` (`configuration.policy.
  KNOWN_FALLBACK_ELIGIBLE_CLASSES`) are ever fallback-eligible; naming any
  other class in a `fallback_policy` does not make it eligible here.
- **No durable policy** — `PolicyCeiling.fallback_policy.permits(...)`
  must explicitly name the failure class (or leave the class dimension
  unrestricted) *and* set `data_recipient_consent=True`; a task with no
  fallback policy at all — the default — stops and reports, never
  attempts fallback.
- **Target route not authorized** — the target route id must be within
  both `fallback_policy.allowed_target_routes` (when restricted) *and*
  the role's own route-profile/ceiling authorization
  (`fallback_role_route_not_authorized`) — fallback never bypasses the
  mixed-team profile that would otherwise forbid the same route change.
- **Cross-provider consent** — when the target connection's `provider`
  differs from the current one, a durable, unrevoked
  `fallback_consent_records` row for that exact target connection/provider
  (`record_consent`/`has_active_consent`) must already exist
  *in addition to* the `data_recipient_consent` policy flag — the boolean
  flag alone is necessary but never sufficient. Naming a data scope on
  that record is mandatory; no fallback ever infers scope from the fact
  that consent exists.
- **Budget** — `fallback_policy.budget`, when set, counts only
  `decision='fallback'` audit rows for the task; exhausting it refuses further
  fallback attempts.

`attempt_fallback` is
the only production call site that ever opens a different route/connection
for a task than its active configuration currently selects. It re-derives
the active revision's ceiling/route-profile/current-connection fresh,
calls `authorize_fallback`, and — only on success — opens the new attempt
via `open(..., launch={"route_override": {...}, "fallback_of":
old_attempt_id, "fallback_failure_class": ...})`, which is audited with
`decision='fallback'` and the predecessor link. Reconciling the old
attempt (`coordinator_recovery`/
`worker_reconciliation`) and rebuilding context canonically
(recovery capsules — never vendor-opaque provider memory) remain the
caller's own responsibility around this call, exactly as for any other
replacement.

### Automatic trigger: `OrchestratingRuntime._attempt_worker_route_fallback`

> Historical implementation. The symbols and algorithm below describe the retired runtime. For the current Rust decision path see [native routing and retained consent](../../project/native-incoming-acp.md#native-routing-and-retained-consent).

`OrchestratingRuntime` wires the actual decision
point: a worker's own `EngineTurnFailed` (the classified
`transport_eof`/`timeout_alive`/`poisoned`/generic engine-error kinds —
never refusal, which is a `PromptOutcome.stop_reason`, not an exception), or a
`capacity_timeout` `PortableError` from
the runtime, can call
`_attempt_worker_route_fallback`, unless the failure is a runtime teardown. A worker whose engine a teardown killed (a host disconnect, daemon shutdown, or the cleanup of a coordinator turn that ended with an unhandled error) is recorded as transport loss for recovery and receives no fallback. That handler:

1. Reads the active configuration revision's ceiling/route-profile/route-
   details (`configuration_route_extras`) fresh — never a cached/stale
   copy.
2. Computes the single deterministic candidate target route (the
   intersection of the role's authorized routes and
   `fallback_policy.allowed_target_routes`, excluding the current route
   and any route this revision never recorded resolvable details for).
3. Reconciles the old attempt first (
   `_best_effort_terminate`/
   `_revoke_worker_channel` — best-effort process termination and trusted-
   channel revocation) and issues a **fresh worker channel** bound to the
   new attempt id (a channel is never valid for a different attempt;
   A prior finding: cross-connection fallback needs its own
   channel-issuance path, closed here via `trusted_channel.issue_channel_tx`,
   the same primitive `_step_channel` uses for a
   first-time delegation).
4. Calls `SessionRuntime.attempt_fallback` (`authorize_fallback` runs
   inside it); on success, updates `delegation_provisioning.attempt_id`/
   `engine_session_ref` for this delegation's idempotency key so
   the runtime's existing coordinator-ref↔attempt-id
   bridge resolves the fallback attempt's own worker-facing events
   (`worker_result`/`worker_question`, always keyed by attempt id) exactly
   as it would for the original attempt — never a second, parallel
   bookkeeping path. Re-delivers the identical brief via the normal
   `_begin_generation_delivery`/`SessionRuntime.open` path (recovery
   capsule + qualified `session/new` instruction delivery, fresh for
   the *new* engine).
5. On any refusal (no policy/consent, denylisted/unknown class, exhausted
   attempt or fallback budget, unauthorized route), records exactly one
   concrete `assignment_failed:...:fallback` event
   (`fallback_refused:<code>`) and returns — **never** a second attempt on
   a third route, never a retry of the same route.

When fallback is never even evaluated (no attempt id to reconcile, or no
real configuration revision resolvable — e.g. a test double with no
configuration behind it), the caller's own plain
`engine_failure:<kind>` message is the only one written, preserving every
pre-existing failure-reporting behavior byte-for-byte.

The former Python fake-engine, real-configuration-revision coverage (not ported) covered: an authorized
engine-failure fallback opening a second route with both attempts audited
and linked; refusal never triggering fallback (open-call count asserted);
cross-provider fallback refused before any session for the target
connection is ever opened; an exhausted attempt budget refusing fallback;
and a running worker keeping its already-recorded route/revision when the
coordinator's own selection changes mid-task.

## Automatic worker routing: tiers, model hints, and ranking

the runtime picks the role's tier (`ROLE_TIERS`, shifted by
the planned `complexity` and by escalation), then a model of that tier (the
nearest other tier when none is usable), then an effort.

### Economy policy

Automatic routing uses four tiers: `light`, `standard`, `deep`, and
`flagship`. The built-in defaults name Astra and Fable as the flagship
families; routing.json `models` can place any model in any tier (see
[Owner-configured models](#owner-configured-models-selection-tiers-and-policy)).
Flagship models are never selected for a role's default tier or because a plan merely says
`complexity: high`; high complexity tops out at `deep` (Sol/Opus class).
The flagship tier requires an explicit runtime escalation after a prior
attempt fell short, or the user's own explicit request for that model family
in the task (see [User-requested flagship route](#user-requested-flagship-route)).
A user `routing.json` pin is also an explicit route choice and remains strict.

The role tier starts from `ROLE_TIERS` and is shifted by complexity (low moves
cheaper; high moves stronger). On escalation, the runtime normally advances the tier;
`flagship` is reserved for escalation. A retry caused by an infrastructure failure
(`engine_failure`, `transport_failure`) or by a worker lost to a runtime restart or host disconnect
(`worker_lost`) does not escalate; other retries, including a retry with no recorded failure class, do. Ordinary standard-tier testing
retries and review fixes keep the standard pool (Sonnet and Sol in the preset;
Haiku and Luna do not stretch into it); other standard-tier retries
escalate normally. If no usable candidate exists in the
requested tier, the configured fallback order searches other tiers. Planner,
general, technical writer and explorer request light, standard and deep for
low, normal and high complexity respectively. Explorer's corresponding
escalated tiers are standard, deep and flagship.

Models are grouped into light, standard, deep, and flagship; the owner may
place one model in several tiers (`models.<engine>.tiers` as a list), which
makes it a candidate of each and runs it at the effort of the tier it was
chosen for. An unavailable
role tier searches the nearest tier permitted by policy; flagship is never a
starting tier except for a node the user explicitly asked to run on it. The bundled preset puts Haiku in automatic selection at the light tier and
denies only its exact Haiku 4.5 identity, `claude-agent-acp/claude-haiku-4-5-20251001`;
`deny` and `providers` still apply. A bare `haiku` token in `deny` would deny
every Haiku id and alias everywhere (see [configuration](../../configuration.md#routing-rules)).
OpenCode routes stay out of automatic selection unless `auto_allow` lists the
exact `opencode/<provider>/<model>` route. A pin is
strict and has priority over automatic selection.

`enabled` is the per-engine list of models Cortex may use at all (Settings >
Models). A model its engine's list leaves out is handled exactly like a
denied one by the selector, dispatch, pins and automatic routing
(`auto_route._denied`); an engine the key does not name keeps its default:
every model on, except OpenCode, whose models stay off until listed. A
refused model reports `route_denied` with a remediation naming Settings >
Models.

Weaker models do light work and stronger models do hard work: a task never
runs on a stronger tier than its own because another engine lacks a model in
that tier. The preset's light tier holds two models, Haiku (Claude) and Luna
(Codex), so light work (including low-complexity planning, general work and
technical writing, and low- or normal-complexity exploration) can run on either
engine; the rank chooses between them by quota, usage and preference. Light
models serve standard work only through `also_standard_for`, which is empty for
both. The rank falls back to
another tier only when **no** engine has a usable model in the task's tier
(`_FALLBACK_ORDER`). Rank version 3 briefly added a stronger model from the
other engine as a `cross_tier` candidate; that was removed in rank version 4,
and older audit rows that carry `cross_tier`/`chosen_cross_tier` stay
readable.

### Owner-configured models: selection, tiers and policy

Every name-keyed rule in this section -- the family and line tier tables, the
Haiku and optional-engine exclusions, the flagship effort ceiling and the
Russian request spellings -- describes defaults from the earlier ranker.
The current runtime uses exact configured model identities; stretch eligibility
is never inferred from a model name. The owner overrides it per engine and per exact
model id with the `models` key of `routing.json` (reference:
[configuration](../../configuration.md#routing-rules)); with no `models` key
every routing decision is the same as before rank version 8.

- **Selection.** `models.<engine>.auto` present puts that engine in LISTED
  mode: exactly the listed models are eligible for automatic routing (`[]`:
  none of that engine's models), the built-in Haiku and optional-engine
  exclusions and `auto_allow` no longer apply to it, and supersede is not
  applied there (an older selected version still runs; `superseded_by`
  stays informational). A model left out is `not_selected`
  (`auto_reason`, route-catalog `automatic`, hint status
  `ignored:auto_excluded`). `deny` and `providers` still win, and a `pin`
  or the model selector still reaches every offered model. Without `auto`
  the engine stays in BUILTIN mode. This is how an optional engine such as
  OpenCode joins automatic routing.
- **Tiers.** A route's tier is, first that applies: `models.<engine>.tiers`
  (`tier_source: configured`), the legacy engine-agnostic `tiers`
  (`legacy_tiers`), the built-in tables (`builtin`), else list position
  (`position`).
- **Policy.** `models.<engine>.policy.<model>` overlays the built-in
  attributes key by key; `null` removes a built-in value:
  `effort_floor`, `max_effort` (without one, a model of the effective
  `flagship` tier stops at `high`), `effort_ladder` (1-3 ascending efforts
  for light work, standard work and standard work that fell short once; a
  ladder holding `max` permits `max` outside the light tier),
  `also_standard_for` (work kinds for which a light model is also a
  standard-tier candidate: the stretch rule below), `preferred_for` (work
  kinds the owner allows this model for. Strict work-kind routing: once any
  model in the effective settings lists a node's work kind, automatic
  selection (normal and escalated rung, quality retries and fix nodes) takes
  only models that list it; an untagged model is not a generalist for that
  kind. The pool is widened to unlisted models only by the availability
  failover (exhausted quota, expired login, provider hold or provider-side route failure; an
  enabled, authorized automatic-list model, including for mandatory review). If no listed model is
  usable the runtime refuses with the visible reason
  `no_model_listed_for_work_kind` (naming the work kind and tier) in the
  `NATIVE_WORKER_ROUTE_BLOCKED` audit event and waits instead of retrying.
  The task's pause reason names it for the owner: a blocked mandatory review
  reads as `no_model_listed_for_review` ("No model may review this work. Add
  Review to a model's Preferred work in Settings › Engines and models"), any
  other kind as `no_model_listed_for_work_kind`; both link to that settings
  page, and the task resumes by itself once a listed model is usable. Its
  "Last attempts hit" list starts again at that resume.
  When no model lists the kind at all, the previous behavior holds: the
  ordinary eligible tier pool serves regular workers (audit `owner_list_exists:
  false`, `mode: no_owner_list`). Among the listed models it is also rank key
  `purpose` below. Retry diversification and stretch work only inside this
  authorized pool; a sole usable listed model is reused),
  `preferred_when` (an owner-written condition that makes that preference
  conditional on the coordinator naming the route; see `purpose` below) and
  `request_names` (extra spellings for the
  [user-requested route](#user-requested-flagship-route); a request,
  work, means or negation word is refused).

`list_route_options` is the coordinator's only source of model names: every
route carries `tier_source`, `selection`, `auto_reason` and its effective
`policy` with each attribute's source; the result adds `affinity` (the
effective engine per work kind, or `null` when it has no auto-eligible route),
`affinity_not_eligible` (the withheld engines), `affinity_source` (`routing.json` or `builtin`
per kind), `role_work_kinds`, `preferred` (only auto-eligible routes per
`preferred_for` work kind, without a `preferred_when` condition),
`preferred_when` (auto-eligible route to its `when` text and `work_kinds`), `flagship` (`routes`, `request_names`, `rule`) and
`stretch` (each light model with a stretch rule: `effort_floor`, `efforts` by
work, `standard_work_kinds`, `standard_candidate_roles`). The `plan_submit`
node schema and the orchestrator's `worker-routing` reference name no model
or engine preference; the former Python guard test for this was removed.
An exact hint may name a route whose model id holds `/` or `,`
(`opencode/<provider>/<model>`; a model id can also contain `,`).

### Per-node implementation classification

`plan_submit.plan.tasks[].work_kind` optionally overrides the role default with
a current work-kind enum. The three implementation ids are
`implementation_backend`, `implementation_frontend` (no visual design), and
`implementation_frontend_design` (layout, styling, markup, responsive layout,
UI components and visual polish). Backend/data/refactor/fullstack/general roles
default to backend; frontend/mobile/accessibility-fixer roles default to frontend
without design. Classification affects preference ranking, affinity and stretch
eligibility, not authorization or tier. It is persisted in plan JSON and survives
retry/fix derivation; absent an override, the actual fix role supplies the default.
Plan hint previews and route audits report the effective classification.

The default preset places Astra and Opus in flagship and deep. Both list
frontend-with-design in `preferred_for`; only Opus is on the default Claude
affinity engine. Frontend design uses the structured preference independently
of the free-text condition. For ordinary work kinds the condition still
requires an exact route hint, which is ignored on quality escalation.
`preferred_for` does not grant tier membership. Existing version-2 files and profiles accept legacy
`implementation` preferences, stretch allowances and affinity: effective reads
expand it to all three new kinds without rewriting saved files. Editable source
rules remain unexpanded so unrelated Settings saves preserve legacy entries.
Explicit new-kind affinity overrides the legacy umbrella.

### User-requested flagship route

The historical heading is retained for links; this rule now applies to **every
configured tier**, not just flagship. Planned exact-route nodes carry the exact
model hint; a request for a role's purpose can also cover an unhinted node,
including mandatory review. Model-authored text is never consent. Authorization
comes only from user-authored text the runtime itself recorded for the same
task:

- every `source_revisions` body of the task -- the initial request and each
  later user message or steer the host delivered (`list_sources` entries,
  `trust_label: user_direct`); and
- the verbatim answer of every question a real user answer resolved
  (`<question_id>:answer`), never the question text, which the asking model
  wrote. When that answer is exactly one of the question's recorded options
  (a typed option number is stored as that option) and the option selects
  exactly one enabled model -- its exact identity, a unique bare ID or a
  configured or derived label -- without refusing, comparing or substituting
  it, the user's choice is the user's request for that model
  (`auto_route._user_sources`, `auto_route._selected_option_mention`). The
  asking model wrote the option, so it selects a model only when, read as a
  whole, it holds nothing but the model's names (vendor words, other spellings,
  a parenthesized exact identity), an affirmation ("да", "yes"), exclusive
  markers ("только", "only"), a means preposition, "please" or
  "recommended", a purpose phrase ("для аудита", "for the review", "to review
  the code"), what it replaces ("Sonnet вместо Opus" selects Sonnet), and a
  request-form request or work verb with its role-noun object ("Использовать
  Opus", "Выполнить аудит только Claude Opus", "Ревью делай через Opus",
  "Switch the review to Opus"), or makes the model explicitly responsible for a
  role ("За аудит отвечает Opus"). A role noun directly before the model needs
  an exclusive marker, a means preposition or a giving verb ("Передать аудит
  Opus"), because "аудит Opus" can be Opus's audit; a work verb needs a means
  preposition, or an object and an exclusive marker, as in prose. Punctuation
  does not split an option. An option that only mentions a model -- as its
  author, subject, possessor or past actor, or with a remark about its quota or
  limit -- grants nothing: "Исправить, как предложил Opus", "Opus исчерпал квоту — продолжить
  автоматически", "Opus уже проверил, пропустить ревью", "Принять результат
  аудита Opus", "Accept Opus's audit result", "Использовать результаты аудита
  Opus", "Согласиться с Opus". An option that is only the model's name -- its
  names, an affirmation, exclusive markers, "please" or "recommended" ("Opus",
  the exact identity, "Только Opus"), optionally after one request-form verb
  of choice ("Выбрать Opus", "Взять Opus", "Использовать Opus", "Use Opus",
  "Pick Opus"; not a giving verb such as "Передать Opus") or with what it
  replaces ("Sonnet вместо Opus") -- has no object, purpose or means of its own
  (`auto_route._bare_choice`), so it selects the model only when a sentence of
  its question asks which model to use for some work
  (`auto_route._question_selections`): a model or route selection frame
  ("Какой моделью выполнить аудит?", "На какой модели гонять проверку?",
  "Какой модели поручить аудит?", "Which model should run the review?") or a
  request-form request or work verb
  whose object is not a result ("Чем выполнить аудит?", "Who should do the
  audit?", "Кому поручить аудит?"), with no possessor, evaluation, finding or
  past-work cue in that sentence. A verb of choice whose object is a role or
  stage noun under an interrogative determiner picks a work product, not a
  model ("Какой аудит выбрать?", "Какое ревью использовать?", "Какой из
  двух аудитов использовать?", "Which audit should we pick?", "Which review
  should we use?"), in either word order ("Какой выбрать аудит?", "Which
  should we pick, the audit?"); a model or route noun, a work verb, a purpose
  word, or a means or locative preposition (`на`, `в`, `во`, `on`, `in`, `at`)
  directly governing the role noun (optionally after one article), before the
  role noun keeps it a choice of the model ("Какую выбрать
  модель для аудита?", "Which should we pick for the audit?", "Какую выбрать
  на аудит?", "Какую использовать в аудите?", "Which one should we use on the
  audit?"). A preposition in an unrelated phrase does not ("Какой в итоге
  выбрать аудит?", "Which should we pick in the end, the audit?" still pick
  a work product), and articles do not count toward the determiner's
  four-word window. In a question, a verb of choice after a modal and `we`/`I`
  ("should we use") asks what to choose. A parenthesized plan-usage note --
  a percentage with only usage words, such as "Opus (квота 52%)" or "Opus (52%
  of quota used)" -- is not part of the option; any other word in the note
  ("Opus (квота исчерпана, 100%)") keeps the option a remark. Under a question about whose result, opinion or past work
  to accept or judge ("Чей результат аудита принять?", "Чьи замечания ревью
  принять?", "Чью проверку аудита использовать?", "Какая модель лучше
  справилась с аудитом?", "Какая модель выполнила аудит?", "Whose review
  should we accept?", "Which model found more issues in the review?", "Which
  model's findings should we use?"), about which work product to pick, or
  with no such sentence ("Аудит завершён. Что дальше?"), choosing "Opus" or
  "Pick Opus" grants nothing. This is stricter than prose on purpose: a missed
  grant leaves the node on its ordinary route, a false one would pin it to a model
  the user never chose. The question text never grants by itself; it gates a
  bare-name option and scopes which purpose the choice covers for an unhinted
  node. An option that names its own work -- a role, stage or purpose word or
  a work verb that says what the work is ("Исправить через Opus"; not a
  generic "Выполнить") -- covers only that work, so after "Аудит нашёл 3
  проблемы. Как исправлять?" it grants Opus without pinning review or audit
  nodes. Otherwise the purpose comes from the question's sentences that ask for
  the model ("Какой моделью выполнить аудит?" → "Opus" covers review and
  audit nodes), or, when none does, from its sentences that neither judge nor
  choose a result or work product (`auto_route._question_scope`). A judging
  sentence never scopes it: after "Чей результат аудита принять? Или
  передать дальше?" the option "Передать Opus" grants Opus without pinning
  review or audit nodes. An unanswered
  question, a different option, custom text that is not an option, or an
  option naming two models grants nothing.

Coordinator prose, model reasons, question text, reports and worker output are
never read for consent. A source must request the complete, case-sensitive
configured engine/model identity, a bare model ID unique across enabled configured
engines, or an owner-configured request label.
No model family or version is inferred from the ID. Paired quotes separate
opaque IDs from prose punctuation (see [settings-only routing](#settings-only-routing)).
Owner-configured labels keep the conservative request/negation grammar below.
Enabled exact identities also support the broader owner-naming forms documented
in [settings-only routing](#settings-only-routing). For labels, in the same sentence:

- within the four words before it, either an explicit request word stands
  (`REQUEST_WORDS`: `use`, `run`, `switch`, `prefer`, `choose`, `request`,
  `requirement`, `используй`, `запусти`, `переключи`, `передавай`,
  `поручи`, `пусть`, `требование`, ... -- "use Astra", "run it on Astra", "switch the review to
  Fable", "используй астру", "требование использования астры"), or a work
  verb (`WORK_VERBS`: `implement`, `review`, `fix`, `сделай`, `реализуй`,
  `проверь`, ...) governs a preposition of means (`MEANS_WORDS`: `on`, `via`,
  `through`, `using`, `на`, `через`, `с помощью`, ...) that stands directly
  before the family, with at most an article or "model" between
  ("implement it on Astra", "Реализуй на Астре", "сделай на модели
  Астра"); and
- that word is in a request form: an English verb opens its clause or
  follows a request-mood word (`please`, `to`, `could you`, `let's`, `then`,
  ...; a verb of choice may also follow `I`/`we`: "I prefer Astra"), and a
  Russian verb is one of its listed imperative, infinitive or first-person
  plural forms and does not follow a past tense, or its past tense after
  `чтобы`/`чтоб`/`что бы` in the same clause (the Russian subjunctive:
  "хочу, чтобы ты сделал аудит через Опус", "чтобы ты использовал Астру")
  when no negation stands anywhere earlier in the sentence ("не хочу, чтобы
  ты сделал это через Опус" is refused); and
- no negation, comparison or substitution word stands within the five words
  before it (`NEGATION_WORDS`: `not`, `never`, `without`, `don't`, `can't`,
  `instead`, `rather`, `than`, `over`, `compare`, `based`, `не`, `без`,
  `никогда`, `вместо`, `чем`, `сравни`, ... -- "don't use Astra", "prefer
  the default route over Astra").

A restrictive selection is also a request (`auto_route._exclusive_selection`):
`только`, `исключительно`, `лишь`, `only`, `exclusively` or `solely` directly
before the mention (a means preposition including `with`/`с`, a vendor word such
as "Claude" or another spelling of the same model may stand between), or English
`only` directly after it, when nothing but a purpose phrase ("for the audit",
"для аудита") or "please" follows the mention in its clause segment, and the
clause before the marker holds nothing ("Только Opus"), only role or stage nouns
without a means preposition ("Аудит только Opus", "For the review only Opus"),
a request-form request verb, or a request-form work verb with its own object or
a means preposition ("Выполнить аудит только Claude Opus", "Do the review only on
Opus", "Audit with Opus only"). An exact identity in parentheses after such a
name ("только Claude Opus (claude-agent-acp/opus[1m])") is the same selection.
"Only Opus found the bug", "Review only Opus" (the model is what is reviewed),
"Аудит делал только Opus", "Тестирован только Opus" (a role stem in any verb form,
including a short passive participle, is not a role noun), "Тесты только на Opus",
"только не Opus" and "not only Opus" grant nothing, and every negation guard below
still applies.

A bare mention grants nothing: a comparison ("compare Astra with Fable"),
an availability remark ("Astra is unavailable; use the default route"), a
quotation or report ("the last report said Astra found nothing") or a
preference for the default route. Neither does a preposition that no request
or work verb governs ("it failed on Astra", "посмотри на Астру", "sent via
Fable", "ревью через Фейбл"), nor a request word used as a noun, a
statement or a report ("the last run on Astra failed", "the tests run on
Astra", "we tried to run it on Astra", "I use Astra daily", "запустили на
Астре", "сделано на Астре", "пытались запустить на Астре",
"использование Астры"). This is a deterministic word match, not an
interpretation, and it errs towards refusing: a request phrased without an
explicit request word or a governing verb ("I want Astra", "Модель: Астра",
"ревью через Фейбл", "let Astra do it", "если запустить на Астре") is
not recognised, the node stays on its ordinary tier, and the receipt shows
`user_model_request.status: not_requested_by_user`, so the user rephrases
("use Astra", "используй Астру"). Conversely, a statement the rule cannot
tell from a request still grants (for example "the plan requires Astra"),
which is why the coordinator's exact hint remains a required second step.
At dispatch, choose runs the exact requested route at its configured tier,
including for non-flagship, light/stretch, high-complexity, retry and fix nodes.
Pins, owner preferred_for/preferred_when ranking, automatic membership,
automatic role tiers and usage at 95–99.999% cannot replace it.
Supported effort and explicit per-model effort constraints still apply.
The audit records basis auto:user_request, decided_by user_request and
user_model_request = {source_ref, family, matched, status: honoured}; the
historical family field holds the exact identity.

Hard deny/disabled/provider/route-profile/recipient authorization, a missing
observed identity or tier/effort policy, engine unavailability and 100% exhausted
quota (with no purchased credits available) refuse with user_requested_route_unavailable and a concrete corrective
reason before dispatch. There is no ordinary-tier substitution. Failure
fallback also refuses a different model identity; an authorized alternate
connection offering the same exact engine/model can still qualify.
Plan submission previews pending_dispatch:user_request with the user source
reference for every tier. Only covered exact-route nodes receive this priority;
other nodes retain automatic selection. Without user consent, flagship remains
escalation-only.

### Configured stretch policy

A stretch model is any owner-configured light-tier model with an
`effort_ladder` or `also_standard_for` policy. No model identity receives
this rule by name. The installation template is owner-editable data, not
a built-in fallback. Setting the attributes to `null` removes them.

- **Effort floor and ladder.** `effort_floor` applies to pins and worker
  dispatch as well as automatic selection. `stretch_effort` uses the
  configured ladder for light work, standard work and escalated standard
  work. For example, a ladder of `high`, `xhigh`, `max` uses those
  steps respectively; escalated light work advances one step. Required
  unsupported steps fail closed rather than silently inventing support.
- **Candidacy.** `stretch_status` records `light_tier`,
  `standard_candidate`, `not_candidate:work_kind_<kind>` or
  `excluded:<reason>`. Standard candidacy requires the work kind in the
  model's configured `also_standard_for`. Normal standard-tier retries
  of those kinds retain the standard pool before generic escalation.
  Ranking, hints, preferences, quota safety and retry diversification still
  apply; stretch candidacy does not guarantee selection.
- **Exclusions.** For ordinary automatic routing, high complexity, deep/flagship work and deep roles
  exclude light stretch candidates, even as a fallback. A model configured with several native tiers (for example light and standard) keeps its other tiers when its stretch promotion is excluded; only a light-only model is denied outright. When no permitted
  route remains, dispatch refuses with `no_available_route`.
- **Audits.** New decisions emit `stretch` (`status`, `candidate`,
  `chosen`, `outranked_by`; pins emit `status` and `chosen`).
  Ladder-derived effort uses `stretch:<tier>` or
  `stretch:<tier>:escalated`. These names do not depend on the configured
  model. The former `luna` key and `luna:<tier>` effort labels are not
  re-emitted. Stored audits/events/reports are not rewritten; historical
  rows remain readable by the existing model/effort/tier summary renderer,
  which does not depend on either policy key.

An exact stretch-model hint serves standard work only when the configured
work-kind allowance permits it, both at plan submission and dispatch.

Only the newest version of each model family per engine is routed
automatically. Family and version
come from the engine-confirmed model id (`gpt-6-luna` → luna 6,
`claude-opus-4-8` → opus 4.8). For a versionless alias, they come from the
engine's display name for the same family (`opus[1m]`, "Opus 5.5" → opus 5.5).
No version table is maintained. `deny` is applied first, so the newest
*non-denied* version wins. A model with no parseable version is never
superseded. Older versions stay selectable in the editor and pinnable. The
route menu shows them with `auto_eligible: false` and `superseded_by`, the
decision records them under `superseded`, and a plan hint naming one gets
`ignored:superseded`. An unavailable or exhausted newest version does not
hand its place to an older one.

`plan_submit` requires every node to provide `model`: `auto`, an engine id, or
an exact `engine/model` route label from `list_route_options`. A non-`auto`
recommendation requires a short `model_reason`; it is optional for `auto`. This is a recommendation only. A model hint is
considered only within the runtime-computed tier (except a
[user-requested route](#user-requested-flagship-route)) and cannot
override pin, deny, providers, availability, or the 100% quota exclusion (a route at 100% with purchased credits available is not excluded). A hint from another tier is recorded as `ignored:tier_mismatch`;
using `auto` delegates all selection to ranking. Legacy stored plans without
`model` retain their old `provider` preference behavior; new plans use `model`.

On escalation, the previous hint is not inherited (a
[user-requested route](#user-requested-flagship-route) is the
exception). The runtime ranks the new
tier and prefers a different engine from the failed attempt when candidates
otherwise tie. An eligible hint is honoured unless the hinted route is
excluded, unavailable or exhausted, or its known usage is at or above 95%
(`HINT_TOLERANCE`, equal to `HOT_PERCENT`) while the tier has a candidate that
is not hot, known or unknown (`ignored:near_quota_limit`, rank version 15).
When every candidate is hot, the hint stays. Plan usage below 95%, whatever
the gap, never moves an eligible hinted route. How often an engine was chosen
before never affects a hint. The owner's preferred models for the work kind
still outrank a hint naming another route (`ignored:owner_preferred`): that
is a legitimate dispatch among the routes the owner chose, not a refusal, and
only a recorded user request for the hinted route changes it. The plan preview
reports both outcomes before dispatch: `preview_status`
`ignored:owner_preferred` with the `owner_preferred` routes, or
`ignored:near_quota_limit` for a hot hinted route. Other hint statuses include
`ignored:provider_not_allowed`, `ignored:not_offered`,
`ignored:tier_mismatch`, `ignored:superseded`, `ignored:auto_excluded`, `ignored:no_candidate_in_tier`,
`ignored:unavailable`, `ignored:escalated`, `ignored:owner_preferred`, and
`ignored:pinned`; the audit includes the reason and status. Older audit rows
may carry `ignored:engine_overused` from the removed count balance.

### Escalation scope and runtime-created nodes (native)

A node is routed as escalated only when the same node id was already dispatched in
the same plan revision (a retry); `NATIVE_ROUTE_SELECTED` records the `revision`, and
an earlier revision that reused the id, or a later review cycle (the cycle is part of
the `_review_N` and `_fix_N_*` ids), starts with ordinary routing. Fix and review
nodes never appear among the plan's tasks, so the runtime stores their routing fields
beside the accepted plan (`plan_json.routing`, replaced with every accepted plan): a
fix node inherits `complexity`, `work_kind`, `provider`, `model` and `model_reason`
from the node it fixes, and a review node routes as `review` work at the highest
complexity of the nodes it reviews, with no provider or model hint.

A reviewer's route avoids the models of the execution nodes it judges (and prefers
another engine) whenever the usable routes offer one; see
[orchestration](../orchestration/index.md#coordinator-return-budget) for the recorded
independence facts and the warning when no other model is available.

### Within-tier rank order

Route choice depends on the task (role tier, complexity, work-kind engine
affinity, coordinator hint) and on each engine's subscription plan usage.
How often an engine was chosen before is **not** an input: frequency is not
evidence of fit, so there is no count-based balance, window or in-flight
count. Hard exclusions are applied before ranking: unavailable routes, `deny`,
`providers`, superseded older versions, strict pins, and quota at 100% without purchased credits. Among
eligible candidates the rank criteria are, first difference wins:

1. Honoured legacy provider preference for a stored pre-model plan (ignored
   when the preferred route's usage is both at or above 95% and meaningfully
   worse -- by more than `USAGE_MARGIN` (10) points -- than an available
   alternative's known usage).
2. Purpose (rank version 9): a model whose `routing.json` `models` policy
   lists the role's work kind under `preferred_for` -- the owner's choice --
   ranks ahead of a new plan's hint, retry diversification and plan usage.
   It never moves a tier or bypasses exclusions. Like a hint, it is passed
   over for quota only when hot (at least 95%) and more than 10 points worse
   than a known usable alternative. The audit records `purpose.status` as
   `none`, `honoured` or `ignored:near_quota_limit`. A conflicting hint loses
   with `ignored:owner_preferred`; coordinators use `auto` when the menu lists
   owner preferences for the work kind. A model with `preferred_when` counts
   as preferred only on a node whose hint names its exact route (the
   coordinator's judgement that the owner's condition holds) and, when its
   `preferred_for` is non-empty, only for those kinds; never on escalation.
   Affinity-bound frontend design is the exception described above: structured
   preferences survive escalation, and the candidate pool is restricted before
   this within-tier ordering. Legacy provider preference remains first for other
   pre-model stored plans.
3. Honoured model hint for a new plan (see above), passed over for quota only
   when hot beside a non-hot candidate.
4. Quota band (rank version 11): a candidate whose known usage is at or above 95%
   (HOT_PERCENT) ranks behind every candidate that is not hot, whether that candidate's usage
   is known or unknown. The criterion sits here, ahead of diversification and affinity,
   so no affinity or diversification preference moves a hot route ahead of a
   non-hot one. Unknown usage is never treated as hot.
5. On escalation, an engine other than the one whose attempt fell short.
6. Engine affinity (effective work-kind suitability). Built-in defaults
   (`WORK_KIND_ENGINES`): backend implementation, frontend without design and
   operations lean to `codex-acp`; frontend implementation with UI design,
   investigation, review, design, writing, planning and analysis lean to
   `claude-agent-acp`; debugging and testing are neutral. `routing.json`
   `engine_affinity` overrides it per work kind (see
   [configuration](../../configuration.md#routing-rules)).
7. Plan usage, only as the last tie-breaker (rank version 15): among
   candidates equal on every step above, the lower exact used percentage
   wins, whenever every compared usage is known. Rank versions 13 and 14
   instead ranked a plan at least 10 points (`USAGE_MARGIN`) less used ahead
   of retry diversification and engine affinity; that usage-gap step
   (`usage`, per-candidate `usage_band`) is removed. Since rank version 14
   the comparison never reaches past the owner's preferred models for the
   work kind (step 2, `preferred_for`): while that preference is honoured,
   usage compares only those models with each other (`usage.scope`
   `preferred`). When the tier has such models but none is honoured -- all
   are hot and meaningfully worse, exhausted or unavailable -- usage compares
   nothing (`usage.scope` `none`, status
   `not_applied:owner_preferred_unavailable`), and the replacement is chosen
   by the quota band, diversification, affinity and engine order. Without
   preferred models usage compares every candidate (`usage.scope` `all`). If
   applicable owner preferences remain configured but their preferred routes
   disappear from the observed catalog or are filtered out by hard
   eligibility, usage still compares nothing (`usage.scope` `none`). This
   does not make an unavailable or ineligible preferred route executable.
8. Stable engine order.

`decided_by` names the first of these keys (`preference`, `purpose`, `hint`, `quota`,
`diversify`, `affinity`, `used_percent`, `engine_order`) that
separated the chosen candidate from the runner-up, or `only_candidate`; a pin
records `pin`. It is never `balance`. The runner-up can be another model on
the same engine, in which case `engine_order` is the usual answer.

Unknown quota is not inferred to exceed the threshold. The audit's usage
status is `unavailable` when any candidate in the usage scope has unknown
usage, `not_applied:owner_preferred_unavailable` when the scope is `none`,
and `active` otherwise. Audits from rank versions 10 to 12 may also show `below_threshold`.
The audit keeps the `threshold` field (the 95% hot band of step 4), the
`active` and `compared` fields, `role: tie_breaker` (rank version 15), and the
raw candidate values. Step 7 compares nothing while usage is unavailable.
Audits from rank versions 13 and 14 may show `decided_by: usage`, a `margin`
and per-candidate `usage_band`. Step 4 applies whatever the usage status: a known-hot route loses to
any non-hot route, including one whose usage is unknown. That does not claim the unknown
route's percentage was observed.

Effort is derived from the runtime-selected tier, task complexity/escalation,
and each model's supported effort list. `effort_basis` records whether it came
from the role tier, escalation step, a stretch model's effort ladder (the
configured stretch rule; recorded as `stretch:<tier>` or `stretch:<tier>:escalated`), or a pin. A pin may explicitly name an
effort; otherwise the runtime chooses a supported effort. An unconfirmed model hint cannot
raise tier or effort; a confirmed user request selects the requested model's configured tier.

The read-only `list_route_options` tool reports currently engine-confirmed
routes, tier and tier source, supported effort, policy, automatic eligibility,
availability and quota band, plus role tiers for low/normal/high complexity
and the `affinity`, `role_work_kinds`, `preferred`, `flagship` and `stretch`
summaries (see
[Owner-configured models](#owner-configured-models-selection-tiers-and-policy));
the former `luna` and `flagship_note` fields are replaced by `stretch` and
`flagship`. It is advisory and may become stale; the
runtime validates the choice at plan submission and dispatch. The server
advertises `listChanged: false`, so clients must call the menu again when they
need a fresh snapshot; there is no push refresh contract.

Audit rows retain the decision under `decision_detail.route_decision`,
including `rank_version`, `role_tier`, tier and effort basis, `model_hint`,
`model_hint_status`, `model_hint_reason`, `diversify_from`, `usage`
(`compared`, `role`, `least_used_percent`), `affinity` (work kind, engine,
`default` or `routing.json` source, and `required: true` for affinity-bound work), candidates with `used_percent`, `hot`,
`quota_state`, `suitability` and `preferred`, `decided_by`,
`excluded_by_policy`, `unavailable`, `superseded`, `purpose` (`work_kind`
and the `preferred` candidates, plus `status` since rank version 9), `stretch` (`status`,
`candidate`, `chosen`, and `outranked_by`, the rank key that put the best stretch
candidate behind the chosen route), and whether usage percentages were
comparable. `rank_version` history: 2 ranked by quota band,
count balance (tolerance 4) and suitability; 3 added plan usage, engine
affinity, cross-tier stand-ins and a two-attempt balance; 4 removed attempt
counts and cross-tier stand-ins; 5 made Luna a standard-tier candidate for
development work; 6 moved the quota band from an early hard cut (right
after `hint`) to a late tie breaker (right before `used_percent`), behind
plan usage, retry diversification and engine affinity, and made the
preference/hint quota exclusion require the excluded route's usage to be
both hot and meaningfully worse (`USAGE_MARGIN`) than an available
alternative's, not merely at or above `HOT_PERCENT`; 7 narrowed Luna's
standard-tier candidacy to testing work only, so other standard-tier retries
and review fixes escalate as before version 5; 8 takes tiers, automatic
selection and per-model policy from `routing.json` `models` before the
built-in defaults, skips supersede on LISTED engines and adds the `purpose`
key between `diversify` and `affinity` (no decision changes without
`models`); 9 moves `purpose` just after legacy `preference`, ahead of hints,
usage and diversification, and adds the hot-and-meaningfully-worse safety
exception for owner preferences (no selection change without `preferred_for`). Rank version 10 gates usage bands and exact-percentage comparison at observed usage >=95% and prioritizes confirmed user model requests across every tier; 11 moves the hot-quota criterion back to right after `hint`, ahead of usage bands, retry diversification and engine affinity, so a known route at or above 95% always ranks behind any non-hot route, known or unknown. Rank version 13 removes the 95% gate from usage bands and exact-percentage comparison: whenever every candidate's usage is known, a plan at least 10 points less used ranks first. Rank version 14 confines that comparison to the owner's honoured preferred models for the work kind and applies none once those models are used up. Rank version 15 removes the 10-point usage-gap step: plan usage only breaks the last tie between otherwise equal candidates, and an eligible model hint is passed over for quota only when hot beside a non-hot candidate.
Rank version 12 adds affinity-bound frontend-design candidate restriction and
structured preference preservation across retries and eligible fallback tiers.
Older rows keep their own fields
(`balance`, `balance_excess`, `cross_tier`, `chosen_cross_tier`) and still
render. These fields are evidence of runtime decisions, not proof of
the exact observed live surface.

The worker card title and each `pipeline.md` assignment line show a one-line
summary of the recorded decision: engine, model,
effort, tier (`light→standard` when the routed model's tier differs from the
task's), hint status when a hint was given, `by <decided_by>`, and the chosen
plan's usage (`usage 42%` or `usage unknown`). On a card the line is at most
80 characters (`CARD_SUMMARY_MAX`): the alias marker, then the hint, then
part of the model name are dropped before anything is clipped;
`pipeline.md` keeps the full line. Count balance is never shown.

### Owner model requests in plain words

Besides the request grammar above, a model made responsible for a role or stage in an
owner message is a request: "за аудит отвечает Opus", "чтобы за audit отвечал opus",
"Opus is responsible for the security review" (`auto_route.assigns_family`). A past form
("отвечал") counts only after "чтобы"/"пусть"; a remark ("Opus wrote the last review")
and a refused or negated mention assign nothing. An enabled model without configured
`request_names` gets its unique last id word as a label (`claude-sonnet-5` → `sonnet`,
`gpt-6.1-sol` → `sol`, `gpt-6-luna` → `luna`; `auto_route.derived_request_names`) when no
other enabled model shares it and it is not a generic word; it matches only as a
standalone word, so `gpt-6-luna.v2` or `vendor/gpt-6-luna` stay other identities. An
audit the owner assigned to Opus once ran on Sol because neither rule existed
(2026-10-22).

Only recorded current user messages and verbatim user answers authorize routes.
A terminated host-imported `<chat-history-summary>` is excluded from authorization:
the installed Paseo formatter joins unescaped multiline entries with a newline,
so a literal `[User]` inside assistant or tool output cannot be distinguished
from a real turn. The summary is an attribution barrier: older grants cannot
survive potentially hidden refusals, and no user revocation is invented from
ambiguous text. Restate a model request or refusal outside that summary.
An unterminated literal opening tag is ordinary user text, so it cannot erase
a subsequent refusal (`auto_route._user_authored`). Emphasis that forbids substitution
("без замены другой моделью", "without substitution", "no substitutes") is
stripped before matching; it does not itself turn a bare mention into a request.
The split subjunctive "что бы" counts like "чтобы". Coordinator `model_reason`
text never participates in authorization, even if it says the user requires the model.

A variant suffix is not part of a model's name: without configured `request_names`,
"opus" names `opus[1m]` (a one-word id without a suffix, such as `haiku`, is matched as
itself). Generic descriptions ("делает/выполняет/проводит", "does/performs",
"handles/owns") do not assign a route: "Opus does code reviews badly" grants
nothing. Use a request ("Use only Opus for the audit"), a restrictive selection
("Аудит только Opus"), an explicit responsibility
construction with a role object ("за аудит отвечает Opus", "Opus is responsible
for the review"), an imperative ("Let Opus handle the review"), or choose a
question option that selects the model. An owner's chosen option "Выполнить аудит
только Claude Opus (claude-agent-acp/opus[1m]), без замены другой моделью" once
ran on Sol because neither the restrictive form nor the chosen option counted
(2026-10-23).
A qualified audit ("security-аудит", "аудит безопасности",
"accessibility audit") names only its specialist, not the code reviewer; an
unqualified "аудит"/"audit" still covers review and both auditors. A worker card
and the worker page show an authorized user-requested route as "by your request".
Auth-loss replacement retains the prior audit's route basis rather than
relabeling automatic or user-requested selection as an owner pin.
The policy-only stage preflight does not read task sources: its reviewer
pin assessment assumes no purpose-scoped request and explicitly reports that limit.

### Ignored model hint notices

An ignored advisory hint does not necessarily mean a different model was selected:
a pin can independently select the same engine/model. The chat stays silent when
the attempt audit binds the same effective engine/model (or requested engine) and
any explicitly requested effort matches. Internal `ignored:pinned` provenance
remains unchanged; matching a pin does not turn a hint into owner consent.

For a genuine difference, the chat names the request, the audit-bound dispatch
route and available effort, and the reason. Missing or conflicting route bindings
remain visible as unverifiable, never as a confirmed replacement. Missing effort
cannot establish an explicitly requested effort match. A dispatch audit is not
native configuration confirmation.

Notices are recorded once per attempt as `MODEL_HINT_IGNORED_SHOWN` by
`route_notices`, under the existing transaction and recovery
boundary. Duplicate audit rows and repeated controller calls do not duplicate
notices; no previous audit or notice is rewritten. This presentation changes
neither route choice nor authorization, eligibility or effort floors.

## Automatic worker routing: unavailable routes

Automatic worker routing (the runtime, called from
`EngineSessionManagerAdapter._resolve_runtime_route` for every worker attempt
that no mixed-team profile or fallback has already routed) skips any route
that the runtime records as unavailable. This is separate from the
fallback above: nothing here re-opens a *running* attempt on another
route. A failed worker's node is retried through the ordinary
`retry_lost` path, and its **next** attempt is routed
without the failed route.

What is recorded, and only from real evidence:

| Where it fails | Evidence | Reason | Scope |
| --- | --- | --- | --- |
| `session/prompt` or `session/new` JSON-RPC error | `data.codexErrorInfo="usageLimitExceeded"` (codex-acp 1.13.0) or `data.errorKind` `billing_error`/`account_on_hold` (claude-agent-acp 0.81.0) | `quota_exhausted` | whole connection |
| same | `codexErrorInfo="rateLimitExceeded"` or `errorKind="rate_limit"` | `rate_limited` | whole connection |
| same | `errorKind="model_not_found"` | `model_unavailable` | that model |
| worker `open()` | `WorkerModeNotConfirmed` (see `claude-agent-acp-adapter.md`) | `configuration_not_confirmed` | that model |
| worker `open()`, engine launch/`initialize`/`session/new` | `EngineTransportClosed`, `EngineTimeout` or `OSError` | `engine_start_failed` | whole connection |

`route_failure` decides the first three rows
from the structured fields alone. Message text such as "You've hit your
usage limit" is never matched, so an unrelated error can't read as
exhaustion. A cancellation, a capacity wait, a policy refusal, an
authentication failure, and a failure before the engine process is created
record nothing.

Each record is one `ROUTE_UNAVAILABLE` row in `runtime_events` on the failed
attempt's task (no schema change). It holds the engine, connection, model (for
model-scoped records), reason, the structured evidence
(e.g. `codexErrorInfo=usageLimitExceeded`), the attempt id and `expires_at`.
It never holds credentials, prompts or engine prose. `availability.active`
reads every unexpired record in the project store, so all tasks of the project
see an exhausted account.

Expiry works like this:

- For quota and rate limits, the reset time the engine itself reported is used
  (`resets_at`: the most-used open window's `resets_at`).
  Codex reads it from its rollouts; Claude merges its adapter's
  `rate_limit_event` with a lazy, zero-cost read of the Claude Code CLI's own
  local `/usage` command (see `docs/features/token-and-plan-usage/index.md`'s "Claude
  plan usage: the local `/usage` CLI"), newest observation per window
  winning.
- Otherwise a default applies: 60 minutes for quota exhaustion and an
  unavailable model, 30 for an unconfirmed configuration, 15 for a rate limit
  or an engine start failure.
- Every expiry is capped at 8 days.

Expiry is the only way a record stops counting. The route is tried again after
it, not before.

Choosing and refusing:

- A recorded route is excluded from `auto_route.pick` without moving any other
  model's tier. Selection otherwise follows the usual tier fallback order, so
  the next usable route may be another provider.
- The existing rule still applies: a route whose engine-reported plan window
  is at 100% is never chosen, unless the provider reports purchased credits
  for that connection (see Purchased credits above).
- When routes are configured but none is usable, `choose` raises
  `no_available_route` (non-retryable). Its remediation names every
  unavailable route, with the reason and expiry. It never silently falls
  back to the coordinator's route.
- A worker is also refused with `no_available_route` when its fixed route is
  recorded unavailable. "Fixed" means the coordinator's inherited route when no
  catalog is engine-confirmed, a mixed-team route or a fallback target
  (`_refuse_unavailable_route`).
- `routing.json` keeps its meaning:
  - `deny` is applied before availability and is never lifted to make room.
  - A strict `pin` whose route is recorded unavailable is refused as
    `pinned_route_unavailable` with the reason, never substituted.
  - `providers` (a list of engine ids, e.g. `["claude-agent-acp"]`) limits
    which engines `auto_route.choose`/`pick` and failover consider; an
    explicitly chosen route is unaffected. A `pin` naming an engine outside
    `providers` is refused as `pinned_route_unavailable`. When `providers`
    excludes every engine-confirmed route, `choose` fails closed with
    `no_available_route` rather than falling back to the coordinator's
    (possibly excluded) route -- that fallback only applies when nothing is
    engine-confirmed at all.

Temporary provider holds (native host):

- Separate from the `ROUTE_UNAVAILABLE` records above, the native service keeps
  an in-memory hold per engine adapter, connection and model (all efforts of that
  model) when a typed provider refusal arrives before any work began: Claude
  `errorKind=rate_limit` or Codex `usageLimitExceeded`/`rateLimitExceeded`, with
  optional validated integer `retryAfterSeconds` or `resetsAt`. Only the class,
  numeric code and timing are kept, never provider text. Free-text messages,
  bare HTTP numbers, authentication, billing, account-hold and model errors
  are not holds.
- The affected worker shows `waiting_for_provider_capacity` (rate or quota
  reason), holds no process or slot, and retries the same route in a fresh
  channel after the later of the reported reset and a growing backoff (5 s,
  doubling to 5 min). One launch probes an expired hold; a success clears it and
  a repeat refusal extends it. Release requires the refused process to be
  confirmed settled.
- It never substitutes a model or route, does not change admission, dependency
  order, owner pause or acceptance, and does not use up ordinary retries.
  Cancellation, pause and stop end the wait without launching. A model on the
  same connection that is not held stays eligible. The local connection-slot wait
  (`waiting_for_engine_capacity`) and the 32-job Start refusal
  (`native_capacity_unavailable`) are different rules.

Retries:

- A routing refusal (`no_available_route`, `pinned_route_unavailable`,
  `invalid_routing_overrides`, `route_denied`) is never retried. It becomes the
  named blocker `worker_failure_not_retryable:<code>: <remediation>`, which the
  coordinator and the stop question show.
- A `fallback_refused:<code>` failure is not retried
  (`worker_failure_not_retryable`), except when its `failure_class` is
  `capacity_unavailable`: a worker whose capacity wait ended and found no
  alternate route. The same route can serve that worker again once a slot
  frees, so it is retried as an ordinary retry, bounded by
  `MAX_ATTEMPT_RETRIES`.
- A failure whose attempt has a `ROUTE_UNAVAILABLE` record (matched by attempt
  id, not by error text) is retried with `route_failure=true` on the
  `ASSIGNMENT_RETRIED` event. Such a retry:
  - does not use up the two ordinary retries (`MAX_ATTEMPT_RETRIES`);
  - does not escalate the model tier,
    because no model fell short;
  - is bounded by `MAX_ROUTE_RETRIES` (6).
- A retry whose failure class is `engine_failure`, `transport_failure` or
  `worker_lost` and whose attempt has no `ROUTE_UNAVAILABLE` record does not
  use up `MAX_ATTEMPT_RETRIES`. Such a retry waits a growing delay of at most
  60 s, and retries stop only after failures have kept repeating for 10
  minutes (see [transient engine failures](../failures-and-cancellation/index.md#transient-engine-failures)).
- A retry whose failure class is `engine_failure` or `transport_failure` (a crash,
  EOF or poisoned session) does not raise the model tier either. Only quality
  causes, or retries with no failure class, escalate, as before.

Known limits:

- An engine that reports exhaustion only as chat text and then ends its turn
  normally, with no structured error, is not recorded. That turn ends as
  `worker_ended_without_result` and is retried like any other.
- codex-acp 1.13.0 puts `codexErrorInfo` on the prompt's JSON-RPC error
  because Cortex does not advertise typed session failures. A client that did
  advertise them would get the failure as a session update instead, which
  nothing here reads.
- A Claude usage-limit turn whose SDK reports no error kind carries no
  `errorKind`, so it is not recorded. The adapter's `rate_limit_event` with
  `status: rejected` still sets that window to 100%,
  which already keeps the account from being chosen; the CLI-read `/usage`
  windows (above) also converge on the same 100% within their own TTL.
- Records are per project store: another project's first attempt on an
  exhausted account still fails once before it records the route.

The former Python suites (not ported) covered classification, expiry, retry
accounting, named refusals, exclusion without
tier movement, cross-provider pick, the reset of the most-used window,
`providers` validation and filtering and
(real provisioning over fake engines: exhausted provider skipped, a dispatch
failure recorded and the next delegation opened on the other provider, a
codex-shaped `usageLimitExceeded` turn recorded until its engine-reported
reset, an unrelated error recording nothing, everything unavailable refused
with each route named, deny/pin/providers interaction, expiry).

## Anti-bypass invariants

- A newly available cheaper model is never auto-selected: nothing in this
  task ever changes `PolicyCeiling`/`RouteProfile`/`FallbackPolicy` on its
  own initiative; every widening requires an explicit, separately-narrowed
  proposal.
- Refusal/cancel/authorization-loss/provider-limit can never reach
  `authorize_fallback`'s success path (hard denylist, checked first,
  unconditionally).
- An already-open attempt never re-resolves its route: `open` records the
  configuration revision/route it was actually launched with once, at
  launch time; a later coordinator selection/profile change only ever
  affects the *next* attempt's resolution (`resolve_worker`/
  `authorize_dispatch`, evaluated fresh per attempt), never a running
  one's already-recorded context (the attempt_effective_context
  precedent, extended here by `attempt_route_audit`).
- Fallback attribution is immutable and additive-only (audit rows are
  never overwritten or deleted outside the standard task-retention path);
  the pre-fallback route stays visible in the same task's audit history.

The former Python suites (not ported) covered pure policy/store units and a
fake-engine-subprocess integration: mixed
engines in one task, the same model name on two connections with no
credential crossover, a live selection change mid-task leaving the
running attempt's audited route unchanged, an unauthorized/unavailable
route refused before dispatch, consent denial refusing a cross-provider
fallback before any data transfer, an exhausted attempt budget, and
concurrent allocation at a connection's own limit).

## Settings-only routing

Routing decisions consume only effective settings and current engine-confirmed catalogs; first-existing project, $CORTEX_ROUTING, then user precedence remains non-merging. The required version-2 marker binds exact per-engine enabled/automatic identities, tier placement and optional policy attributes. Absence or invalidity is a visible migration/repair error, never a reason to use built-in model names, families, list position, or the installation template at runtime. Unlisted and renamed identities are not automatically eligible. A coordinator recommendation is limited to options generated from the same effective settings and current catalog; final dispatch revalidates eligibility. Preferences rank only inside eligibility. Role tier/complexity fallback is generic policy and cannot infer a model's quality from its name.

An explicit user request authorizes the complete, case-sensitive configured
`engine/model` identity, including provider nesting and punctuation in the ID.
A bare model token also matches when that exact model ID belongs to exactly one
enabled engine in the effective settings; no built-in family or name inference
is used. A shared bare ID grants neither engine. The plan preview retains an
ambiguity diagnostic asking the coordinator to obtain an explicit `engine/model`;
a unique bare match is explained as naming the model without its engine.

Whole whitespace-delimited tokens and isolated paired double or single quotes,
backticks, `«…»`, `“…”` or parentheses are supported ("Claude Opus
(claude-agent-acp/opus[1m])"; `(engine/unit.v2)` still never names `engine/unit`). One terminal prose punctuation character
(`. , ! ? ; :`) is accepted for a recorded request, including an unquoted
`Use engine/unit.`, unless the longer token itself names another enabled
configured ID (for example `unit.`). In that case it is identity data, never
consent for `unit`. Quote the intended exact ID when punctuation is ambiguous.
A request for `engine/unit.v2`, `engine/unit-extended` or `engine/unit[wide]`
cannot authorize `engine/unit`. Prefixes, suffixes, case changes and partial
provider paths grant nothing for a different identity. A period inside an
identity (`gpt-6.1-sol`) is never a sentence end, so the request grammar reads
the whole identity with its request verb.

For enabled exact identities (qualified or bare-unique), a means preposition
directly before the token (`на`, `on`, `via`, `with`) is a request, including
`Часть 2 на gpt-6-luna:` and `Part 2 with codex-acp/gpt-6-luna:`.
A request-form verb anywhere in the same retained user message governs every
exact identity in it, even when the model list precedes the request or spans
sentences. These deliberate owner-naming rules can include an exact token in
an otherwise descriptive sentence; there is no inferred model-family grant.
Negation/comparison/substitution guards apply around each mention. A refusal,
unavailability or cost word anywhere in the mention's own clause blocks a grant
(either side of the mention). Quota and limit words are not refusals: "Сделай
аудит на Opus в пределах лимита" and "Do the audit on Opus within the token
limit" request Opus and revoke nothing; substitution or stop words ("instead", "replace",
"stop", "except"; Russian equivalents) block only when they come before it. The
governing request verb must sit in the same clause as the mention. Message-wide
governance of a model list applies only to an identity that stands alone in its
clause, such as a listing item. A refusal of a model in a newer user message
revokes an earlier grant for that identity (the recorded `user_model_request`
status becomes `revoked_by_user`); a comparison or remark declines a grant without revoking one.
A negated request verb does not govern a later list. A verb in a different user
message cannot authorize a bare list.

Separately configured `request_names` retain their existing case-insensitive
label/ending and conservative local request matching; no label is inferred from
an ID, and message-wide/direct-preposition grants do not apply to labels.
Only retained user sources and user answers supply grants, never plan hints,
questions or model output; a user's chosen option is that user's answer.
Source references and exact matched text are retained. A grant does not
bypass enabled/deny/provider, observed-catalog, availability, hard authorization
and exhausted-quota checks. Confirmed user requests override automatic membership
and role tiers, but never those hard checks. These current identity rules
supersede the historical family recognition examples above.

The public policy/model-settings-default.json is validated install-only data. Fresh installation creates only missing owner settings without replacement. Existing settings/profiles require explicit preview/apply migration against exact checked revisions and profile-specific candidate data; see [model-policy migration](../../project/packaging.md#model-policy-installation-and-explicit-migration). Unknown or ambiguous portable coordinator bindings remain unavailable diagnostics; no substitute account or route is selected.


### Settings-only quota applicability

Model-window associations are optional `quota_windows` settings, never a built-in family/version substring table. Exact per-engine labels map to `models: null` (shared), exact model lists, or an explicit empty exclusion list; duplicate labels are refused. Unmapped windows conservatively apply to every model, including exhausted windows; no numeric evidence remains unknown rather than zero. The same effective first-existing routing file governs route menus, automatic selection and failure reset lookup. Invalid reset policy cannot erase a genuine engine refusal: availability retains its bounded default expiry. Provider time/cache/authentication algorithms are unchanged; ranking compares plan usage whenever every candidate's usage is known. See [exact field, diagnostics and migration semantics](../../configuration.md#exact-quota-window-associations). The route menu includes `quota_window_policy` with effective rules and its conservative-unmapped decision, while raw status remains provider evidence.

## Short model texts: cheapest model of the least-used connection

Task titles, Commit and squash messages, and outgoing Push summaries are not
worker dispatches and do not pass through role tiers or role consent grants.
Each uses at most one model route: among routes allowed for automatic choice (enabled, not denied,
listed in `auto`, with a tier placement) on Claude or Codex native connections,
each connection offers its cheapest model by tier (`light`, then `standard`,
`deep`, `flagship`; equal tiers by model id), and the connection whose plan
limit is least used wins. The plan reading is the same one ranking uses (the
highest used percentage of the connection's live windows, honouring
`quota_windows`). Connections with a reading below 95 % come first, lowest
first; then those without a reading, which is unknown and never zero; then those
at or above 95 %. Equal keys keep the fixed order Claude, then Codex, then
connection id. A model with no tier placement has no known cost and is never
chosen. The chosen route runs one prompt in a minimal ACP engine session
launched exactly as the route's engine sessions are (for Codex only through
Cortex's verified native launcher), read-only, with no MCP servers and every
permission denied. When it fails, times out or returns nothing usable, a
fallback text is used and no other route is tried.
The choice and its reason are in the service's `short-text.log`; see
[short model texts](../../cortex-workspace/local-task-execution.md#short-model-texts).
