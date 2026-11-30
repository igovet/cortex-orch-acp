---
name: documentation-sync
description: Update affected project knowledge after verified changes while preserving manual documentation.
---

# Documentation synchronization

## Responsibility

| Role | Work |
| --- | --- |
| Coordinator | Assess documentation impact and assign affected paths with the implementation or as independent work |
| Assigned implementing worker or technical writer | Apply this skill, confirm source-backed facts and update only affected documentation |
| Runtime's mandatory independent review | Check material documentation claims against source, commands and links |

The coordinator may inspect bounded project source, report evidence and public
artifacts read-only to reconcile cited revisions and decide scope. Workers own
project edits and checks; the coordinator does not rerun project checks. A stale
or absent index does not automatically require harvest. The coordinator source-read
restriction in knowledge-harvest applies only to harvests, not ordinary work.

The worker assigned the affected documentation applies this skill. The
coordinator does not read another role's `SKILL.md`.

For ordinary completion, include related documentation in the implementing
worker's assignment when practical. Use a separate technical writer when the
documentation is independent work or needs distinct ownership. Supported impact
requires the affected updates and proportionate verification before acceptance;
a supported no-impact conclusion needs no token edit or extra worker. If
inspection is incomplete, gather bounded missing evidence or leave the impact
unresolved.

## Assess impact before planning

- Follow the target project's documentation conventions. Inspect relevant indexes,
  existing guidance and bounded source evidence. Affects documentation if the
  change would make a durable claim wrong or leave a material new behavior
  unexplained: for example an interface, default, example, workflow, deployment,
  security boundary, or architecture that maintainers rely on.
- **Updates needed:** include affected paths or a bounded discovery scope, ownership
  and checks in the plan. Assign the smallest coherent update, normally with the
  implementation, and verify claims against the change actually delivered.
- **No updates needed:** record a short, evidence-based reason in the plan, for
  example an internal refactor preserving the behavior and architecture described
  by the relevant pages. Do not add a documentation edit or assignment just to
  show that the assessment happened.
- **Unclear:** plan bounded inspection and revisit the assessment once evidence
  arrives. Ask the owner only when an unresolved requirement or permission
  actually needs their decision, not for routine documentation synchronization.
- Reassess during plan revisions and when results establish a different impact.
  Do not leave known stale guidance for a separate harvest. Explicit harvest or
  refresh still owns broad documentation census and rebuilding.

## Inputs for the assigned worker

- Verified behavior, architecture, interface, command or ownership changes.
- Exact affected index/page paths, requirements and preservation boundaries.
- Relevant reports, source routes and known uncertainties.

## Work sequence

1. Read applicable indexes and linked pages for the assigned scope.
2. Confirm consequential claims in source, tests or executable configuration.
3. Preserve manual material outside generated blocks unless its change is authorized.
4. Update durable knowledge, public guidance and examples only where affected.
5. Validate changed links, anchors, commands, terminology and stated behavior.
6. Publish an ordinary Markdown report using the live draft creator's guidance.
   Use an optional declared Markdown example only when it resolves a real content
   question. Standard skill/reference reads do not authorize reading manifests,
   databases or other runtime internals.

## Verification and completion

- The runtime's mandatory review checks material claims; list them in your report.
  Do not add a reviewer assignment to the plan; no special publication kind exists.
- A supported no-impact conclusion can use existing evidence without a token edit or extra worker.
- Missing inspection is not proof of no impact. State unverified facts and unrun checks.
- Required updates and their verification must finish before task completion.
- Record findings and follow-up in your report as unresolved; the pipeline is
  runtime-owned and the coordinator decides the next action from your report.
- Harvest already owns its documentation work; do not duplicate it under another label.
