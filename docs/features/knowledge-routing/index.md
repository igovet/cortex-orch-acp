# Knowledge routing

Knowledge routing is model-owned guidance for selecting relevant project
reports, skills and references. Broad harvest and refresh require an explicit
user route; repository state alone never activates either.

Bare `/harvest` can be the first request in a project session. It creates
durable, source-backed project documentation for future Cortex orchestration;
optional text specifies scope. `/harvest-refresh` updates existing documentation
against current source. Neither command requires an earlier task or report, and
neither means “summarize this chat.” Workers publish the project map under
`docs/project/` and `docs/features/`, with those directories' `index.md` files
as the entry points. Later tasks can select relevant linked pages, confirm
material claims against current source and request a refresh explicitly when
the broader inventory needs rebuilding. Completion still requires real worker
reports, independent review, runtime verification and the completion invariants.

For a refresh that changes documented behavior, defaults or output, the writer
searches existing documentation and examples for the old semantics after
writing, inventories affected executable examples, compares safe executions'
exact exit status and stdout with the documentation, and records any that cannot
be verified. A separate worker inspects current source and post-write pages
as the mandatory independent reviewer. Even a one-writer documentation task
receives review and runtime verification; passing checks do not prove every
semantic claim in a document.

Every later coordinator task receives a compact project-document catalog in
its task context: canonical project root, available index paths, source revision
and provenance. This makes the durable knowledge discoverable across sessions
without loading every page into the prompt. The coordinator follows only links
relevant to the task. A missing or ambiguous catalog is reported as such; it
cannot stand in for a successful read of the documents.

The coordinator may pass already-known source pointers in a **Known locations**
block (`path:line`, symbol and brief relevance). Workers read those sources
first and expand discovery only if the hints are insufficient or the task
affects a contract or documentation. Hints are not freshness proofs; workers
check current source. The runtime passes no pre-resolved code-index project
name; the prompt tells workers to call `list_projects` once and select the
project whose root matches the workspace. This avoids forwarding
coordinator transcripts. Structured digest-bound locations and discovery-time
metrics are deferred; prompt delivery alone does not establish a latency or
quality improvement.

Each new worker attempt also receives a fresh bounded, versioned catalog in
the actual worker engine prompt, including planned assignments, continuation
attempts and mixed-engine teams. It advises the worker to read a relevant
present index before broad source searches. An absent index leaves the worker
free to discover the project with bounded searches. Catalog titles and linked
documents are explicitly lower-trust data; delivery does not establish that
the worker followed the advice or read any page.

The catalog is bounded: it accepts at most 128 files, scans at most 4096
filesystem entries, reads at most 256 KiB per file and 2 MiB in total, and keeps
at most 128 skip diagnostics. Symlinked documentation roots and entries are
excluded. When a bound is reached, the catalog records an explicit truncation
diagnostic; it never presents an incomplete catalog as complete.

Workers use the canonical project and bounded report cursors. A missing or
stale index justifies a bounded discovery assignment; it does not authorize
private store inspection or silently broaden the task. Reports cite their
source revisions and unresolved gaps.

## Routine documentation updates

For changes in a target project, the coordinator checks documentation impact
before proposing or revising the plan, even when the owner does not mention
writing docs. If behavior, interfaces, examples, or durable maintainer guidance
would become inaccurate or incomplete, the plan includes the affected updates
and how to check them, usually alongside implementation. If existing guidance
stays accurate, the plan records why no edit is needed. If impact is unclear,
the plan calls for bounded inspection rather than assuming no impact.

The coordinator revisits the assessment against the work delivered. Independent
review checks for stale or missing guidance, even when no documentation file
changed. This is ordinary scoped work, not a harvest or an automatic rewrite of
the project documentation. The runtime still owns permissions, scheduling,
review and verification.

Repository instructions in `AGENTS.md`, the current `docs/project/` and `docs/features/` pages and
`SECURITY.md` are authoritative for this product. The knowledge-harvest skill
governs only the harvest workflow. Historical plugin-era census and
host-qualification procedures are not part of the route.

## Source-backed fact memory

The runtime derives fact memory from its own project-file read and write
receipts when an execution result is recorded. A fact carries the source
report, plan revision, assignment and attempt identities, operation, project-relative source
path and SHA-256. A failed result also retains its structured blocker category
or a check failure with its observed or unverified status. When a failed check
binds to one complete command event from the attempt, the fact also carries
that event's identity, its exit code and a fixed label for recognized command
families and actions. The command result describes the historical attempt.
Report bodies, excerpts, blocker prose, command arguments and output, and file
contents stay outside this memory.

The execution brief can include a versioned selection under `fact_memory`.
The selection prefers relevant facts from the current task and can include
matching project history. The strategy checks the assignment's effective
scope and the file's current SHA-256 in the receiving checkout. A changed,
missing, unreadable or unsupported source makes its fact stale for that
checkout and keeps it out of the brief. Another linked checkout can still
match the original digest. The section uses at most 2,048 serialized bytes and
includes a digest of its selected facts. These facts are historical evidence
and carry no access, verification or acceptance authority.
