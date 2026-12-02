# Performance targets

**Status: targets are planned; recorded local measurements below describe implemented behavior, not full product qualification.**

Targets, not measurements or guarantees. Record hardware, OS, GPU, build, dataset and measurement method.

| Metric | Target | Measurement |
|---|---|---|
| Cold desktop board | <700 ms | process launch to interactive board on reference Ubuntu |
| Keystroke to glyph | <50 ms | instrumented input-to-paint, physical devices where feasible |
| Scroll/drag | 16.7 ms per frame, no run over 3 dropped frames | frame timing in representative scenarios |
| Desktop idle memory | <150 MB per window | settled process RSS, report shared-process caveat |
| 10,000 events | 60 fps, viewport-bounded DOM | synthetic history with frame and node counts |
| Terminal | no visible stutter; graphics-context loss falls back safely | bounded PTY output fixture and context-loss test |
| Android Now | <2 s cold start, <5% janky frames | physical-device startup and gfxinfo |

Baseline both 500 tasks and 10,000 events; avoid full-screen rerender on streaming updates. Missing or unreliable instrumentation must be reported, not called a pass. Feasibility and budget failures block a performance claim.

## Desktop tab retention diagnostic (2026-12-02)

On Linux 7.0.0-44 with an Intel Core i5-14600K, headless Chrome 158.0.8127.88
ran the no-paid seeded web loop at 1360×820 with GPU acceleration disabled.
The driver opened 20 tabs, visited Home, Inbox, Board and Archive, cycled through
three 1,200-row conversations, and scrolled repeatedly toward earlier history.
It then revisited three open conversations and closed 19 tabs. This deliberately
reuses heavily paged histories; it is not a test of 20 independent executions.

| At 20 tabs | Before | After |
| --- | ---: | ---: |
| Mounted tab views | 20 | 3 |
| JS heap after forced garbage collection | 693.4 MB | 145.1 MB |
| DOM nodes (Chrome DevTools counter) | 356,075 | 90,287 |
| Elements attached to the document | 219,226 | 33,233 |
| Rendered transcript rows across panes | 23,976 | 3,597 |
| JS event listeners (Chrome DevTools counter) | 1,072 | 396 |
| Active timeouts / intervals | 2 / 5 | 2 / 5 |
| Open event streams / web sockets | 1 / 1 | 1 / 1 |
| In-flight bridge RPCs (checkpoint / peak) | 0 / 7 | 0 / 7 |
| History RPCs (cumulative) | 174 | 174 |
| Main-thread long tasks (count / total / longest) | 128 / 11,028 ms / 159 ms | 125 / 9,799 ms / 132 ms |
| Sidebar section click to route shown (p95) | 483 ms | 427 ms |
| Task click to confirmed transcript shown (p95) | 605 ms | 544 ms |

Chrome DevTools supplied the heap, node, listener and socket counters. In-page
instrumentation counted timer handles, bridge requests and long tasks (50 ms or
more). Click timings include CDP dispatch and readiness polling, not native
input-to-paint. The one socket is Vite hot reload; the event stream is the web
bridge. The web loop does not exercise native history-follow or its queue.
Across both runs, all targeted clicks opened their destinations. The installed
app's complete loss of click response was not reproduced.

Each parked tab used to retain its entire rendered screen and the last
workspace state and index it read. The growing DOM and heap, with stable active
timers and connection counts, identify retained views rather than accumulating
pollers or a growing bridge backlog in this fixture. The three most recently
used views now stay mounted. Older eligible views release their rendered
content and reopen on demand; [tabs with unsent work or terminal state stay
mounted](SCREENS.md#tabs-desktop). This bounds screen duplication, not the
number of open tabs or the size of one conversation.

Reopening released views still costs work. After closing to one tab, both runs
had about 11,300 attached elements; immediate post-close JS heap was 63.2 MB
before and 92.6 MB after, and the longest task through teardown was 159 ms
before and 173 ms after. Those single checkpoints do not establish idle memory
or a latency guarantee. The [web-loop launcher](../project/verification.md#fast-workspace-web-loop)
and the focused `packages/workspace-ui/test/tabs-flow.test.tsx` tests reproduce
the navigation and retention checks.

## Proposed budgets pending acceptance

The rows below are proposals from backlog items. They are not measurements and are not accepted targets until the owner accepts them and a recorded measurement exists.

| Metric | Proposed target | Measurement | Source |
|---|---|---|---|
| Git status, diff and log, warm read on a 5,000-commit fixture | 100 ms each, with zero Git subprocess spawns during the call loop | in-process timing on recorded hardware | [CW-G01](backlog/CW-G01.md) |
| Android small-file editor bridge | 256 KiB bound per load or save | payload size and load timing on a physical device | [CW-I05](backlog/CW-I05.md) |

## Native read-path diagnostic (2026-11-11)

On the reference Intel Core i5-14600K (20 logical CPUs), Linux 7.0.0-42,
Rust 1.99.1 debug test build and Python 3.12.13, a disposable format-12 store
contained 1,000 saved tasks (one bound RECOVERING execution) and 100,000 retained
history update rows. No owner store or running application was opened.

The executable experiment is
`cargo test --locked -p cortex-core --test read_latency -- --ignored --nocapture`.
It alternates 10 warmups and 100 measured calls per route on the same fixture.
The old route is a persistent Python stdio child calling the real WorkspaceAPI;
its startup is excluded. Native measures the reusable Rust provider plus reply
serialization, **excluding service socket, Tauri, UI rendering and polling delay**.
This is not a like-for-like desktop end-to-end speedup or a release gate.

| Read | Python p50 / p95 / p99 ms | Native p50 / p95 / p99 ms |
|---|---|---|
| First 50-task page | 5.721 / 8.639 / 10.069 | 4.376 / 7.147 / 8.588 |
| Bound task detail/state | 1.576 / 2.245 / 2.770 | 0.292 / 0.523 / 0.695 |

The measured median reductions are about 1.3× and 5.4× respectively. The fixture
represents populated storage, not 1,000 simultaneously executing agents. History
content rendering and cold startup were not timed. Native task-page byte budgeting
is additive, avoiding repeated serialization of each growing page prefix.
These direct reads did not measure the gap between a commit and its delta. See the
[service broadcast diagnostic](#native-delta-broadcast-diagnostic) for that separate
measurement. A delta for a known task avoids a task-list or machine-facts
refetch but still rereads related bounded history/decision/result pages. A delta
that introduces a task uses the paired native and product board reads to place it
with its saved membership before publication.
No installed desktop, rendered GUI, paid live run or zero-Python qualification
is established by these measurements.

## Cold board diagnostic (2026-11-11)

An authorized SQLite backup of a populated format-12 project was opened read-only:
2,864,820,224 source database bytes, 68 saved tasks, five executions, 703,052
runtime events and 52,726 host updates. Its two saved sprints had 36 and 31
members. The project task-page index was present; its first 51 identities took
0.032 ms in a Python SQLite probe. No migration, index installation or owner
store mutation was needed.

The shared Rust task-projection implementation read all 68 task DTOs (74,221
serialized bytes) in 8.548 ms. The former eager dependency, including full
conversation replay for all executed tasks, took 786.590 ms total, 32 history
pages and 2,667 visible rows on that same copy. This is a single diagnostic sample,
not p95, a physical cold-disk test, or process-launch-to-paint measurement.
It excludes socket, bridge, Python product/worker helpers and rendering.

The executable read-only diagnostic requires an explicit authorized database copy:

```sh
CORTEX_BENCH_COPY=/absolute/path/to/copy.sqlite3 cargo test --locked --offline -p cortex-core --lib copied_store_board_and_eager_history -- --ignored --nocapture
```

Batched native boards now separate placement and saved sprint membership from
conversation/worker enrichment. Existing bounded task pages remain available;
the board batch refuses more than 1,000 tasks or a reply above 768 KiB instead
of silently truncating membership. A persisted display-only board provides the
first view on subsequent launches; see [recovery](consistency-and-recovery.md#confirmed-board-on-launch).

## Idle and background work

With nothing changing, CPU is effectively zero; with work running, cost follows real updates.

| Work | When it runs | Bound |
|---|---|---|
| Project queues in the service | every 2 s the owning child compares file stamps of the store and the product record; a full pass runs only if they moved | no database connection while nothing moved; one full pass at least every 60 s, because project file changes announce nothing |
| Reading a result for the queues | once per task version, at most 60 s old | a finished or removed task's result is not read at all |
| Writing the product record | only when a pass changed it | an identical write would otherwise wake the next pass and every reader |
| Review actions in a product read | once per task version, at most 30 s old | kept in the machine's state directory; accepting a result still reads it fresh |
| Folder observation in a product read | one at a time per folder; reused for at most 30 s while the folder's change signal is unchanged | the signal is HEAD, the index entries, the identity, size and change times of every tracked and unignored untracked file, and the change times of the folder, of every directory holding such a file and of each untracked directory Git lists as a whole (four bounded Git listings and one `stat` per file and directory), so creating or removing an empty directory moves it; one bound remains: an empty directory created or removed inside a directory that holds only empty directories is not seen by the signal, so a product read can show the older digest for up to 30 s; in a plain folder the signal is a metadata-only walk of files and directories, excluding the private stores but still counting dependency directories as content; a nested checkout, more than 100,000 paths, or a file or directory changed in the two-second guard window prevents reuse; accepting a result (manual or automatic), integration, check reruns and verification always observe fresh |
| Earlier-format folder digest in review actions | only for a result whose verification was recorded before its task was adopted by the native runtime, at most once per 30 s per folder, one at a time | a verification the native runtime recorded is compared with the native folder observation alone (a result it no longer matches is stale without walking the folder again); a product read reuses the last one while it is younger than 30 s, even if the folder changed since; a read that arrives while one is being taken gets the previous one without waiting if it is at most 60 s old, and otherwise waits for the running one; a folder not read for 60 s is forgotten; accepting a result, integration and reruns always take it fresh |
| Repository snapshot | per read | one at a time per project; reused for at most 30 s while the saved tasks' checkouts, baselines and retained integration sources, the commit drafts, every ref, the worktree list, the fetch marker, the origin URL and the folder change signal of every checkout (as above, taken for all checkouts at once) are unchanged, and no Git-changing command or owner Git action ran through the service since (each ends reuse at once); a checkout without a usable change signal makes the read fresh. Plain folders also reuse the snapshot, using a metadata-only walk that skips reserved entries and dependency directories Code lists on demand. Within a read each checkout's status and each distinct baseline diff is read once, however many saved records share it. A baseline diff is decided over the display limit (400,000 bytes) from the patches of the paths modified on both sides alone, read without rename detection and stopped at that limit; only otherwise is the full diff read, also stopped (its Git child killed) at the limit. Commit line counts are computed once per repository and commit (at most 4,096 commits for each of 32 repositories), only for commits not seen before, in up to eight parallel reads alongside the checkouts. A reused snapshot's relative commit times can be up to 30 s old |
| Code tree folder reads (`repo.list`) | on Code's open, its return to view, Refresh files and the owner's save there; one more read per folder the owner opens; never on a timer | one call carries the overview and up to 32 open folders. The overview is two `git ls-files --others --directory` reads (ignored, untracked) that never enter an ignored or untracked folder, at most 5,000 entries from at most 1 MiB of Git output; a folder read is one `readdir` of that folder alone, at most 500 entries shown of at most 100,000 looked at, and one `git check-ignore` for all listed entries. Ignored trees never enter the repository snapshot. Measured 2026-11-17 on this repository (about 1,540 tracked files and about 393,000 entries under ignored folders), in-process debug build, best of five: open 8.1 ms (20 overview entries, 1.3 KB), opening `target` 3.4 ms, `node_modules` 3.6 ms, `.workspace-build` 4.1 ms, `target/debug/deps` (3,365 entries) 19.2 ms for 500 shown and 2,865 counted (42 KB). Wall times of one test process, not of the installed app |
| Empty directories in a folder observation | with every observation | wholly Git-ignored directories (build output, dependency folders) are not entered, so a large checkout is walked in milliseconds; a walk over 300,000 entries outside ignored folders (or one that meets an unreadable directory) stops once, incomplete, and is not repeated; its digest then matches no other observation, so such a folder's results cannot be accepted until it can be observed in full; a failed listing of the ignored folders makes the folder unobservable instead of walking it another way; every observation, including verification and acceptance, uses the same rule, so their digests agree. Upgrading from a build that also counted empty directories inside ignored folders makes a result checked before the upgrade read as changed once, until its checks run again |
| Same-branch commit facts in a product read | per read | reused for at most 30 s while every ref, HEAD, the index, the recorded writes, the uncommitted paths and the recorded files themselves are unchanged; a recorded file changed in the last two seconds, or an inspection that reached its 4 s bound, is never reused |
| Ready-to-merge facts of a product read (`task_facts_presented.rs`) | one background inspection per folder at a time, up to three tasks at once | a screen's read (`defer`) never waits for it: it gets the last answer for an unchanged folder, every ref and the same task record (at most 30 s old), else the last answer marked `refreshing` (at most 60 s old), else a `pending` marker with the reason "Checking this task's files against its target branch…" and no commit offered; the window then makes one settling read, which waits for that inspection (at most 25 s) and has exactly what an inspection of the current folder says. Measured 2026-11-17 on an installed build before this change, cold (more than 30 s after the last read): `product.facts` took 0.07 to 0.37 s on projects with no task in Ready to merge, 11.6 s with four, 12.3 s with five and 26.7 s with eight, about 3 s per such task, and 2.0 to 2.7 s warm on the project with four; every read of any task in such a project, a task in review included, waited for it. Committing and merging inspect fresh |
| Folder observation of a screen's facts read | waited for at most 500 ms | a result whose check against the project folder is not known by then is shown from its own record (summary, version, runtime checks) with Accept off, the reason "Checking the result against the project…" and nothing else offered; the observation keeps running and the settling read that follows takes it over. Accepting a result still observes fresh |
| What a window reads in the background | only what a screen on view shows: a board, sprint or task page holds interest in its project's facts, a Git, worktrees or Code page, a task's Changes or Code tab and the merge dialog in its Git data too | a project no screen shows gets no facts or Git read at all; its board, sidebar row, badges, Inbox and question notifications follow its runtime events and the board read those events cause |
| Worker rows in a facts read | only for the task on view (its page, or the task previewed on a board) | a project on view with no task on view reads none; an explicit read for a project no screen shows still carries every started task's rows. Measured on a fixture of ten started tasks with three workers each: 184,921 bytes of worker rows for every task, 18,493 for the task on view |
| Facts reads while a task streams | only for a project on view with a task on view or a Git screen; at most one in flight per project, the next 5 s after the request that asked for it, or as soon as the read in flight ends if that is later | updates in between collapse into one trailing read, which a long read never pushes a further 5 s back; a task on view whose state moves (phase, runtime or execution state, wait reason, execution) is read at once, so its workers arrive with that state; the repository is reread only with a Git screen on view, and then only when a task's state moved or the owner's own Git action made it stale; none while the window is hidden; the conversation and board updates themselves are not delayed |
| Event journal poll in the service | 500 ms after activity, doubling to 4 s while empty | any request to the project's child resets it |
| Opening a screen | once, as it opens or a parked tab is shown again | moving between pages of the same project and kind reads nothing more |
| Git screen on view | on open, after the owner's own Git action or a merge, on its Refresh Git status control, and every 30 s (`GIT_VISIBLE_REFRESH_MS`) while it is on view and the window focused | files change outside the app without any event, so this one light refresh stays; none while the window is hidden or another window has the focus; a failed repository read is retried on its own (3 s, doubling to 30 s) only while such a screen is on view |
| Return to the window | on focus or on becoming visible | rereads only the projects on view, and only what is older than 10 s (`FOCUS_STALE_MS`); facts reach the screens only when they differ, as data, from what the screens last received, and a project whose facts did not change keeps its records in place |
| Machine facts | about every 5 minutes, lined up with the engine limits snapshot, while the window is visible | the startup configuration read publishes the channel’s saved machine name before waiting for project settings. The same subscription updates the title bar after a confirmed rename. The sidebar also shows engine limits; the machine overview is read when a screen that shows it opens (again only when older than 60 s), joins this poll only while such a screen is on view, and is never read at startup |
| Engine limits refresh in the service | one background pass when a settings read asks for it, at most one pass per 15 s, each connection at most once per 5 minutes | no thread runs between reads: with no window reading settings, no engine CLI starts |
| Sprint loop in the service | once per project at start or activation; on an owner or loop change of a sprint or task record; on a runtime task event while the project has a sprint in motion (a queue running, planning, or a result waiting for an automatic settle); every 30 s for such a project as a safety tick | at most one pass per project per 2 s however often it is woken; a project with no sprint in motion costs nothing between changes; automatic acceptance rides the same passes |
| Conversation history | only for the task on view (its page or board preview); newest-first, in pages sized for the window and capped at 100 rows. With ordered history the first reveal looks for a complete coordinator reply and about one screen of entries, up to a budget of about 150 rows. Later reads use the same cursor-bound page size. Forward reads follow task stream events. Earlier pages are prefetched near the visible boundary | at most one forward or first-window read in flight per visible task. The next streaming read starts at least 120 ms after the previous began. A parked task's in-flight page does not hold the next task's request in the client. A forward read seeks through the display tables' (session, seq) indexes (in-memory synthetic session, debug build: about 5,100 SQLite VM steps, 1.5–2 ms, to read 10 new rows after 200 or after 10,000 rows). A service without forward cursors reads the whole conversation. Incomplete reads are never cached |
| A view's first reveal (`first-view.ts`) | once per machine, project, task and execution in a window | the conversation waits for its latest transcript window, its execution's questions and the first facts read naming the task, then shows all of them at once; nothing else (Git settlement, older history, report bodies, other tasks) is waited for; the questions of the task on view are read on their own first, and the board's read of every task's questions waits for that read, for at most 5 s (`FIRST_VIEW_MS`); a slow first read is waited for with the skeleton however long it takes, and only a genuine failure or going offline shows what was confirmed with a notice naming the rest; a view already shown is never gated again |
| Worker and coordinator activity | first screen from the rows the worker's facts already carry | about one screen of the newest rows is drawn; held rows are drawn as the reader nears the top, and the next older page is read (`workers` with its cursor) only once all held rows are drawn; the service's first page is fixed (up to 200 events per worker), so this bounds what is drawn, not what that first read sends; rows read stay with the Work details pane while another worker is picked |
| Working indicators | animated only while something is pending | a pressed control's bar sweeps by `transform` after 150 ms; a loader icon turns in 12 steps (0.9 s a turn while waiting for a reply or a page, 2.4 s for a long-running working status); all are removed when the work settles and paused in a parked tab or a hidden window; reduced motion pulses opacity every 2 s instead |
| Refresh on machine events | per project: its first event at once, the rest coalesced to one read 250 ms later (`PUSH_GAP_MS`), or 15 s while hidden; an event during a read only queues its project, read as soon as that read ends | only the project the events came from is reread, and one project's events never hold back another's; a remote access change rereads only an open remote access page, and a project's runtime change (`project_state`) only that project and its status, or everything when its activation changed |

What the queues change reaches the screens as a push notification from the child, not by rereading on a timer. Store signals and index stay the same objects when a read changes nothing. `createTicker` in `packages/workspace-ui/src/freshness.tsx` is the timer a screen should use: it stops when the window is hidden or the surrounding `ScreenActive` value is false, so a kept-alive screen that is not on view does no background work.

### Recorded on the reference machine

2026-11-09, Intel Core i5-14600K (20 logical CPUs), NVIDIA GeForce RTX 4060 Ti, Ubuntu 26.04.1, Linux 7.0.0-42, WebKitGTK 2.52.6. CPU below is **percent of one core**, from process/thread CPU ticks divided by `SC_CLK_TCK=100` and monotonic elapsed time, not lifetime `ps %CPU`. Production was observed read-only: no window interaction, debugger attachment, signal, restart or store mutation.

The running production package was `1.0.6+z20261109230427716121.sha256.a8a03c9ae02f22fd.local`. Its runtime identity matched the checkout's preceding stamp. Installed scheduler, launcher and ACP agent hashes matched the checkout: this was **not merely an old installation missing Gate**. Archive timestamps are normalized to epoch, not useful build times. The queue threads were already cheap; synchronous reads on `acp-reader` were the largest cost.

| Process / state | Production with window, 12.103086572999018 s | Checkout / isolated observation | Method and limit |
|---|---|---|---|
| Launcher, project A | 48.08690712816958%; reader thread 47.839036472869736%, queue 0.1652471035332288% | 0.49999453364311486% for one **empty activated** disposable project over 6.000065596999775 s | Real service binary with current checkout Python and fake-engine fixture, not an equal populated-project comparison |
| Launcher, project B | 26.191665910016763%; reader thread 25.94379525471692%, queue 0.1652471035332288% | No equal populated-project process measurement | Copied-history comparison below isolates the changed code instead |
| Launcher, project C | 0.5783648623663008% | No equivalent third-project fixture | Same live process delta |
| Rust service | 1.9829652423987454% | 0 ticks in the activated fixture's 6 s window; also 0 ticks over 5 s unactivated | Installed Rust executable, isolated HOME/XDG and socket, current checkout Python |
| Tauri desktop | 4.213801140097334% | **Not measured with rebuilt checkout assets** | The GTK harness below is not Tauri; cached desktop binaries embed pre-edit assets |
| WebKit web process | 9.584332004927269%; main thread 7.105625451928838% | 0.3999948493462252% unchanged, 5.999927302482397% with one visible fixture update/s | Separate software-rendered fixture, not identical production data or GPU |
| WebKit network process | 0 ticks | 0 ticks in both 5 s fixture windows | Same process-delta method |
| GNOME Shell / Xwayland | 14.376498007390905% / 0 ticks | Not comparable: private Xvfb used instead | GNOME's total includes other applications; this cannot all be attributed to Workspace |
| Short-lived helpers | 82 new descendants observed across **both release and dev service trees**: 54 Python, 24 Git, 2 bwrap, 2 opencode | No engine/store helpers in the UI-only fixture | 100 ms discovery sampler; lower bound, not an exhaustive process count or production-only CPU attribution |

The production window later exited without intervention. With no window, the same production service was 0 ticks and its three launchers were 0.24940823637275134%, 0.12470411818637567%, 0.24940823637275134% over 8.018981365999934 s, with no new descendants observed. That is a second production state, **not a checkout-after result**. A copied populated store showed seven COMPLETED runtime records, not paid tasks executing.

#### Proven costs and repairs

- Saved owner attachments, measured 2026-11-17 on an installed build: the private product state of one project held six owner messages with inline screenshots (4.9 MB of a 5.2 MB file). Every product call parsed the whole file, every save rewrote and synced it, and every `product.read` took 1.6 to 5.4 s and returned 5.7 MB to the window (`product.facts` 1.5 MB). Attachment bodies are now private content-addressed files beside that state (see [attachment files](consistency-and-recovery.md#attachment-files)); the state, every reply and every command carry a reference of about 150 bytes per file. With the same six messages as a fixture (six 600 KiB screenshots), the saved messages shrink from 4,916,468 to 1,748 bytes of JSON. Bytes are read only when the owner opens a file, or when the service hands the files to Core or builds a planning prompt. The installed timing after removing those payloads was 0.32 s and 0.8 MB per `product.read`; the remaining reply is per-task records and sprint plans, not attachment bytes.
- Repository snapshot (`repo.snapshot`), measured 2026-11-17 on a 1,560-file checkout with seven worktrees (three of them prunable), five saved task baselines on two old revisions and two recent commits that each touched about 1,600 files. The installed service took 6.3 to 11.7 s per call (once 24.8 s under load) for a reply of about 131 KB, and the window asks for it every few seconds. Per call it ran, for each distinct baseline, `diff --name-only` (about 0.45 s, spent in rename detection over about 1,400 added and deleted paths) and the rename-detecting `diff --unified=3` (about 0.5 s before its first bytes; the read then stopped at the display limit and reported the diff as over it), and `log -n 100 --shortstat` (1.2 s; the same `log` without statistics takes 10 ms). Measured on the same checkout with a test build of the changed code, the same task context and no other change: a first read after start 0.73 to 0.95 s (the statistics of one 1,601-file commit, about 0.63 s, bound it; later reads never compute them again), a read after a change 0.23 s, and an unchanged read 55 to 66 ms. The over-limit baselines are now decided in 10 to 15 ms each. The new reply equalled the installed service's reply field for field except two files another writer changed between the two reads. These are wall times of one test process, not measurements of the installed app.
- Full conversation replay: four executed tasks, 1,105 visible rows in 22 pages on the **same private database copy** took 1197.3164510000001 ms CPU with installed history code versus 302.5701240000001 ms with checkout code. This is measured CPU per complete read, not a process-percent prediction. The copy passed SQLite quick-check; source file stamps moved during copying, so it is diagnostic data, not an exact live snapshot. A separate stable copy also passed quick-check. Profiling attributed 2.524 of 2.973 seconds to repeated validation of growing page prefixes. Construction now validates single rows and the final page with additive UTF-8 byte accounting. Cursor, identity, unavailable-content and page-size checks remain.
- A conversation history page walked its whole session once per tool row. Each tool row merges its call's earlier updates, and that lookup used the session index only, so it ran `json_extract` on every earlier update of the session. One late page of a long task took seconds, and a whole conversation read grew with the square of its length. At the time, a running task's conversation was reread page by page after each change. Each page holds the project's single native read connection, and the delta reader for that project may wait on that connection. The former scheduler drained each round's polls before starting another, so one long conversation could slow live updates across every project. The independent readers remove that shared wait. A read queued behind a long page could pass the desktop's former 35 s request deadline (`service_timeout`; reads now have none, see [slow reads](consistency-and-recovery.md#slow-reads-are-waited-for)). Measured on synthetic in-memory sessions with a release build, three updates per tool call and about 1.3 KB per update, before the change: the full read took 1.7 s at 1,500 updates, 6.5 s at 3,000, 21.4 s at 6,000 and 84.5 s at 12,000. The initializing schema now adds `host_updates_by_call` (see [runtime indexes](../project/storage.md#runtime-indexes-and-offloaded-worker-activity)), and the history and coordinator lookups use it. On smaller synthetic updates, full reads of 1,651, 3,151, 6,151 and 12,151 updates took 33, 62, 122 and 431 ms with the index. Without it they took 533, 1,755 and 7,079 ms; the 12,151-update read was not repeated without it. Pages read the same with and without the index. These figures were not measured on an owner store or in the installed app. The index is built once, the first time the runtime writer opens an existing store. On a private copy of one real `host_updates` table (59,766 updates, 43 MB, warm page cache), the build took 70 ms and added 3.5 MB, and the lookup plan then used `host_updates_by_call`.
- The window previously replayed every task's history on every refresh. Complete histories are reused until the task or execution changes, relevant journal events arrive, or the owner sends input. If the journal cannot be read completely, changed project history is reread conservatively; incomplete history reads are not cached.
- With a native board, every executed task's complete history was read inside one details read, and nothing was published until all of them finished with the watermark unchanged. On 2026-11-17 the installed service was measured with read-only `history.page` calls against a 3.2 GB release store without `host_updates_by_call`. Ten executed tasks held 7,872 visible rows, read in 92 pages. One complete pass took about 466 s, with the window's own reads running at the same time. Single pages took 0.1–15 s, and the longest conversation (1,554 rows, 18 pages) took 91 s. The board read itself took 2–9 s while it queued behind these pages. Any stream event in those minutes discarded the pass, so with a working task no conversation was ever shown. Conversations are now read and published per task, outside the details read (see [consistency and recovery](consistency-and-recovery.md)). The cost of one conversation read is unchanged by this; the per-tool-row lookup above sets it. History pages remain serial per project.
- A streaming conversation lagged by minutes and showed a message cut off mid-word. Each change of a running task reread its whole history from the first page, so the screen was always one complete reread old, and a message still being streamed was shown as of the chunk the last complete read reached; on the installed build a 1,554-row conversation took 18 pages. Every history page now names a forward cursor, and after the first complete read the window reads only the rows written after the ones it holds, driven by the task's stream events; only the conversation on view is read this way. A page's newest position is now taken from each table's own maximum through its index, and its rows from each table's (session, seq) index separately, merged in order; before, the newest position was a maximum over a union of the whole session. Measured with `cortex-core` `projections::history::tests::a_forward_reads_cost_does_not_grow_with_the_history_before_it` (in-memory synthetic sessions, debug build): reading 10 new rows took 5,193 SQLite VM steps (1.5 ms) after 200 rows and 5,056 (2.0 ms) after 10,000 rows. The installed app and an owner store were not measured. After a local commit, the project's reader can wake immediately when idle; commits from another process still rely on its 250 ms fallback. Neither interval bounds the full trip to a rendered conversation.
- Historically, every streamed message chunk was its own fully synced store commit. On a busy HDD commits topped out at about 25 per second, the 128-job writer queue filled, and tool calls were refused with `busy` or `storage_unavailable`. The first chunk after stream inactivity is now due immediately. A continuing stream shares a commit in up to 40 ms on an available writer, with earlier flushes for a full batch, an ordered ordinary write or shutdown. See [consistency and recovery](consistency-and-recovery.md) and [commit durability](../project/storage.md#commit-durability).
- Sandboxed command preparation walked the whole project twice per command (once stating every entry for hard links, once listing every directory for nested private entries) and resolved every denial path again for each hard-linked file. On this 549,000-entry checkout (379,000 entries in one build directory) audited commands took 1.96 s median, 2.4 s p90 and 22 s at most to prepare, and up to 222 s on a loaded HDD (`native_command_sandbox_unavailable`). Preparation now makes one parallel pass that only states writable regular files (see [permissions and containment](../features/permissions-and-containment/index.md#git-and-tool-state)). Measured with `native_command_sandbox::tests::preparation_benchmark` (read-only profile, whole project as write set, debug build, warm cache, five rounds): before, the preparation took 1,686 to 1,772 ms and its hard-link walk alone 1,226 to 1,254 ms; after, 223 to 263 ms, of which the scan took 159 to 184 ms for about 490,000 entries, the bubblewrap probe 12 to 23 ms and the overlay probe 10 ms. A cold first round took 1.1 s. It stays proportional to the number of entries: no scan is cached, because a link count changes without any directory changing. The installed app was not measured.
- A long conversation showed nothing of its latest part for minutes after a restart. Its first read in a window paged `history.page` from the first row, 100 rows a request. One real task held about 22,000 rows in one session (13,270 updates and 8,965 transcript rows), so the first open after a service restart needed more than 220 sequential requests before the latest messages appeared. A first read now starts at the end with `history.earlier`. It reads backward pages of one screen's worth of rows (from the window's height, at most 100) until about one screen of entries is held or about 150 rows are, so a conversation of messages opens after one request and one whose steps fold together after a few. The service binds every history cursor to the page size it was read with, so the earlier reads and the forward reads that continue that conversation ask for the same size. Earlier parts are prefetched when the boundary is near the viewport, including on open, resize and upward scroll, with one earlier read in flight per conversation. Each read checks for visible progress after each bounded page and continues across invisible pages until there is more to show or the beginning is reached (see [consistency and recovery](consistency-and-recovery.md)). A backward page reads each display table through its (session, seq) index before its position. Measured with `cortex-core` `projections::history::tests::a_backward_read_seeks_and_does_not_grow_with_the_history` (in-memory synthetic sessions, debug build), the newest 100-row page took 40,102 SQLite VM steps on a 200-row session and 40,432 on a 10,000-row one. The Workspace UI `conversation-earlier` test bounds the first open of a 22,000-row scripted history at four requests. The installed app and an owner store were not measured.
- Slow Git completion previously emitted a full-refresh request. If the refresh outlasted the Git cache, it spawned another slow Git read and repeated. Completion now publishes facts, not another full task/history read. A superseded completion keeps the last confirmed facts until the next read of that screen. A failed repository read also keeps them, but while a screen showing that project's Git is on view it is retried on its own after 3 s, doubling up to 30 s, and a success publishes facts the same way; so a cause fixed outside the app (a folder's permissions, a Git lock) clears without a restart or an event. A refusal with an owner-readable reason (for example an unsafe private folder) is shown as the review's unavailable reason.
- Project facts (`product.facts`) of a project with hundreds of workers took most of the read deadline, and the reads queued behind each other. Measured 2026-11-25 on a private copy of a 191 MB release store (17 started tasks, 362 workers, 13,266 activity rows, an 8.4 MB reply cut to the frame), warm page cache, release build, through the opt-in `machine::task_facts::owner_facts_perf` harness: the whole-project read took 6.4–8.3 s and the read of the task with 144 workers 1.4–1.6 s. The installed service had timed out at 30 s on the same request. The frame fit serialized the whole reply again after each cut of a worker page, so its cost grew with the square of the number of workers (72 s of a 97 s read in an unoptimized build). Each worker's narration lookup walked every message of its session, and each listed edit rescanned its channel's write requests. The fit now accounts for each cut by serialized sizes and serializes the reply once to confirm it, with the same cuts and cursors; narration seeks `host_transcript_by_message` (see [runtime indexes](../project/storage.md#runtime-indexes-and-offloaded-worker-activity)); and edit receipts are read once per channel. After the change the same reads took 1.19–1.27 s and 0.51–0.55 s. The first initializing open built the index and the planner statistics in 116 ms and 41 ms. These figures were not measured in the installed app.
- Permanent status animations consumed frames with no progress. In the same 29,120-node fake worker view on private Xvfb, two `spin` animations produced 52.199276486711554% WebKit CPU, 18.7997394243329% GTK host CPU and 14.19980318220889% Xvfb CPU over 5.000069302999691 s. Disabling motion in that window reduced these to 5.999922910590467%, 0.3999948607060311%, 0 ticks. After static-indicator CSS, a fresh unmodified fixture measured 0.3999948493462252%, 0.1999974246731126%, 0 ticks respectively. The status words/icons remain; the busy control retains a delayed static underline. Actual streamed updates still paint.
- Static indicators made the window look frozen: a pressed control showed a still bar and a waiting page showed only words. Motion is back, bounded to what is pending. A loader exists in the page only while its work is pending, moves by `transform` or `opacity` alone on a small element, and turns in 12 discrete steps, so the page draws about 5 (working status) or 13 (reply wait) frames a second instead of 60. A parked tab and a hidden window (`html[data-hidden]`, set from `visibilitychange`) pause every loader, including the bar on the control's `::after`. `test/interface-rules.test.ts` fails any repeating animation outside these loaders or any loader keyframe that changes more than `transform` and `opacity`.

Reproduce the current no-paid UI measurement with `timeout 30 node packages/workspace-ui/test/webkit-cpu.mjs`. It builds production transforms and measures five windows on the 29,134-node fake worker view, isolated HOME/XDG and an automatically selected private display. It asserts that no animation runs with nothing pending, that a pending button runs `ws-busy-run` and stops when released, that a running task shows only the slow `spin`, that a hidden window runs none, and that at least three updates arrive. Measured on 2026-11-11 (WebKitGTK 2.52.6, software rendering, compositing off; WebKit web process CPU of one core, Xvfb in brackets): nothing pending 3 s, 2.6665274419353255% (0); a pending button 3 s, 6.999861825084384% (0); a running task's working status 3 s, 4.333250653457365% (0.6666539466857485%); the same window hidden 3 s, 1.6666423853470422% (0); working status with one update/s 4 s, 11.999822825641104% (0.999985235470092%). Earlier static-indicator figures above used 5 s windows and are not directly comparable.

Before this change, with one update/s, GTK host was 0.5999927302482397%, Xvfb 0.19999757674941324%, network 0 ticks, WebKit 5.999927302482397%. The software display disables compositing **only in this harness**; production compositing and sandbox configuration are unchanged. These are not real-GPU or whole-installed-application qualification.

The older per-call queue measurements remain useful historical diagnostics: 365 ms before caching versus 2.9 ms for a forced cached pass and 0.04 ms for `Gate.due`; product-read helper 452 ms versus 116 ms. They are not substituted for observed after-process figures. No inferred “below 0.1%” or calculated facts-round percentage is used as a measured result.

**Rebuild and reinstall the production package for these changes to take effect.** Source edits and restamping do not change an already running installation. No desktop archive was built or installed during these measurements.

## Board updates and action feedback

A confirmed column change now renders in its destination in normal layout,
regardless of whether it came from a background event, a saved-view handoff or
an owner action. There is no automatic card flight, temporary clone, or
column-width or neighboring-card animation. Board cards cannot be moved by dragging.

Create, Start, Close, Accept and Delete show a request status in the relevant
control, card, composer or dialog while the command reply is pending. That
status does not mean the action has succeeded and does not move any task.
When the reply arrives, the status clears; the separate **Updating confirmed
state** notice covers reconciliation, and refusals or uncertain and partial
outcomes use the existing recovery paths.

## Action latency, recorded

2026-11-11, checkout source, Intel Core i5-14600K (20 logical CPUs), Linux 7.0.0-42, Python 3.12.13 / SQLite 3.50.4. CPU-only disposable fixtures, warm page cache, no owner stores, paid engines or production services. These figures do **not** qualify installed-desktop click-to-paint, GPU rendering or the full 37-task workload.

| Hot path | Before | After | Method |
|---|---|---|---|
| Split-tool activity lookup | 2.4357 ms | 0.00352 ms | Median of 21 queries over 10,000 synthetic task events; old query/no activity index versus new query/index, no ANALYZE |
| Helper startup plus logs.folder | 85.88 ms | 55.28 ms | Median of nine fresh invocations of the former Python machine helper (since removed) with private temporary state, before/after deferring the attachment import; recorded history, not reproducible today |
| Acknowledgement plus local confirmed rename | Previously awaited a full refresh (not timed in this fixture) | 0.1614 ms | One Node/jsdom store measurement with an immediately acknowledged fake command and unresolved facts; **not input-to-paint or real IPC** |
| Normal project facts helper count | product.read + workers + repo.snapshot | product.facts + repo.snapshot | Contract/count regression: product and workers compose in one process, while repository inspection overlaps |

A writable Store open adds `task_events_by_activity_ref` and `runtime_requests_by_operation` without changing format 12. Non-initializing inspection/live opens never install them. Worker split-tool queries use `+assignment_ref` and `ORDER BY +id`: on this SQLite version, removing only ordering preference still let the assignment index win. The measured plan is `SEARCH task_events USING INDEX task_events_by_activity_ref (task_id=? AND <expr>=? AND id<?)`, with a temporary ordering B-tree. The regression compares complete before/after worker-page projections and checks the plan, not a hardware-dependent timing threshold.

The UI now settles action replies independently of reconciliation. Known task/sprint/checkout actions reread only their project, without capabilities or machine settings. Registry changes still reread those contracts. A newer reply fences older in-flight reads and requeues their scope, on success or error. An interrupted unscoped read retries with a full snapshot and matching facts, bypassing event-scope narrowing even if the adapter consumed the earlier invalidations. Synchronization stays pending through that replacement read. Facts notifications that arrive during a coherent read are applied after it when the port numbers its facts reads (`ProjectFacts.readOrder`, in the order the reads began): facts whose read began earlier than the installed ones are dropped, so they are never replayed over newer facts. Task-detail (enrichment) updates arriving during the read are likewise applied after it, version-checked. Neither starts another coherent read; before, a board read slower than the port's 100 ms presentation bound re-armed itself indefinitely and kept Updating confirmed state on screen. Unnumbered facts still queue a follow-up read of their project; duplicate notifications coalesce, and unchanged later polls need not notify again. The notice clears once the late board and facts replies of the read have arrived (`WorkspacePort.presented`, bounded to 10 s). Starting title generation (`generate_title`) neither fences reads nor shows Updating confirmed state; its end rereads the project. Queued reads run one project at a time, the action's own project first, and a queued read of every project last, so explicit scopes are never consumed by event narrowing and a project read never widens into a reread of every project. A read the port began before an owner action never stands in for the read after it, and a project whose read such an action discarded is read once more after the action only when no read after the action covered it. The task read and the facts read of one coherent read are asked for together, and so are a project's native board and product board. Ordinary non-overlapping event and action reads remain project-scoped; requested changes are never applied on refusal or unknown outcome. Confirmed renames and sprint queue controls display locally; Updating confirmed state distinguishes the subsequent read from action submission. Errors retain the last confirmed view and retry without replaying the command. Sprint routing uses already-read product identities rather than spawning sequential product reads across the registry. Planning/settings actions that depend on current sprint contents still reread that one product before changing it. Product reads compute repository presence, branch and common directory once per call (a 40-task regression requires three Git queries total, not per task).

The isolated SQL/initialization/count checks were the former Python test `test_workspace_performance` (removed; not reproducible today).
UI receipt, pre-reply-read, refusal, scope and helper-count checks:
`npm --prefix packages/workspace-ui test -- test/store.test.ts test/real-port.test.ts`.

Remaining costs: the helper still starts a process per bundled read/action (no persistent pool or shipped bytecode added); worker activity still has per-tool queries and growing-prefix byte accounting; product attachment bodies still cross IPC; child requests and history replays remain serial; Store connection setup, outbox-driven version churn, repeated contract validation and the machine-wide owner-record lock remain. Reworking those ownership/identity boundaries needs its own measured qualification, not a wholesale Rust rewrite justified by these microbenchmarks. Bulk sprint deletion already avoids per-task VACUUM; no new lock or reclamation policy is introduced here. Installed fake-engine click-to-paint for open/start/close/delete/send/accept/tab-switch remains unmeasured: no desktop archive was built or installed during this work.

## Editor bundle and input, recorded

These are recorded facts about the built desktop bundle, not a qualification. The input figure comes from WebKitGTK under Xvfb with software rendering, not the reference machine, so it does not satisfy the keystroke target above.

| Fact | Value | Method |
|---|---|---|
| Editor chunk | 335,682 bytes, 106,950 gzipped | `vite build` output, `gzip -9`; loaded the first time a file opens, never at startup |
| Language grammars | one chunk each, largest 103,894 bytes | same build; loaded only for a file of that language |
| All JavaScript in the bundle | 2,059,446 bytes in 20 files | same build, including the 1,144,519-byte main chunk |
| Input to second frame, 5,000-line file | median 33 ms, worst 43 ms over two runs of 40 inserts | `insertText` to two animation frames; two frames at 60 Hz is about 33 ms, so this is bound by the frame rate |

## Sprint graph, recorded

The sprint plan's Graph view draws its tasks and edges as SVG and moves the whole drawing as one layer: a pan or a zoom gesture writes only that layer's transform, once per animation frame, and touches no signal. When the gesture has been still for 120 ms the drawing is redrawn at the new scale, with its detail level, label lengths and minimap visibility. Selection and search change only the classes that differ. Layout is a pure function of the plan's keys and dependencies, memoized on them.

These are recorded facts, not a qualification. They come from `node packages/workspace-ui/test/sprint-graph-render.mjs`: WebKitGTK in the layout gate's container under Xvfb with software rendering, on a generated plan of 200 tasks and 382 edges in the Graph view at 1440×900 with the conversation shown (a 780×583 canvas, the whole graph fitted). Frame times are intervals between animation frames while a synthetic wheel event moves the view each frame, so they cannot fall below the 60 Hz interval. The budgets are the design's, for the real desktop app, which this environment is not.

| Measure | Budget | Recorded |
|---|---|---|
| Layout, 200 tasks | 30 ms | 0.2 to 2.6 ms by plan shape, median of 5 in Node (`test/plan-graph.test.ts`) |
| Pan frame, p95 | 16 ms | median 16 ms, p95 17 ms, worst 22 ms over 120 frames |
| Zoom frame (Ctrl+wheel), p95 | 33 ms | median 16 ms, p95 17 ms over 120 frames |
| Selection, press to second frame | 50 ms | median 22 ms, worst 37 ms over 6 picks |
| Status filter, change to second frame | 50 ms | median 36 ms, worst 53 ms over 6 changes |
| Redraw at a new zoom after a key press | none set | median 98 ms, worst 159 ms over 5 presses |
| List to Graph, to second frame | none set | 85 ms |

With WebKit's compositing left on, as the desktop window runs it, the same run (`sprint-graph-render.mjs bench composited`) recorded pan and zoom p95 18 ms, selection worst 64 ms, filter worst 45 ms and a 182 ms worst redraw. Before the drawing moved as one layer, writing the transform into the SVG for every frame gave a pan p95 of 53 to 60 ms in the same setup. The pan p95 is 1 ms over its budget as measured, and one filter change of six went over 50 ms. No culling of tasks outside the view is built; at 200 fitted tasks every task is on screen anyway.

## Scrolling, recorded

These are recorded facts from the scroll gate, not a qualification: `node packages/workspace-ui/test/scroll-perf.mjs <label> [surface…]`. It builds the static bundle with the layout gate's fake data made long (`scroll` in `test/layout-fit-fixture.tsx`) and runs `test/scroll-perf.driver.mjs` in the `cortex-workspace-rendered:ubuntu26.04` container: WebKitGTK 2.52.6 at 1440×900 with **compositing on, as the desktop window runs it**, software GL on a private Xvfb, not the owner's GPU or the Tauri window. On each surface it finds every element that scrolls more than 300 px and scrolls it three times: a scrollbar drag from one end to the other in 120 frames and back in 60 (twice: the first pass is the first look at never-painted content), and the real mouse wheel turned 24 notches each way through X (`xdotool`). A script installed before the page's own records frame intervals, the forced style/layout time at the start of each frame, the time of every scroll and wheel handler and ResizeObserver callback, and every DOM change. WebKitGTK gives page script no style-recalc or layout counters and its inspector server did not start in this build, so layout is measured as that forced-flush time. Page timers count whole milliseconds. `idle` instead watches pages untouched for 70 s; the `-live` surfaces scroll while the task streams one update every 400 ms, five times the service's coalesced pace. Limits are p95 ≤ 22 ms, no frame over 50 ms, at most 3 % of frames over 25 ms, scroll and wheel handlers ≤ 4 ms, an update taken in ≤ 8 ms; what does not meet them yet is listed in the script's `KNOWN` table as a ratchet, printed on every run, and fails the run if it gets worse. Evidence goes to the git-ignored `.design-evidence/conversation/scroll-perf/<label>`.

What was found, measured before and after on 2026-11-10 (fake data: 60-task sprint, 77-card project board, a 200-task sprint, 31 projects in the sidebar, a 300-turn conversation, a 1,500-note worker feed, a 4,000-line file, 400 commits, 40 changed files of 300 lines, 900 lines of terminal output):

| Cause | Evidence before | Change | After |
|---|---|---|---|
| The facts poll serialized every project's facts with `JSON.stringify` to compare them, then delivered every project's facts once more after the full read, and re-installing a project's facts moved its records to the end of each list, so the screens' structural sharing saw a changed state | a 1,268 ms and a 975 ms frame at 30 s and 60 s on an untouched board; 14,828 DOM changes (14,043 rewrites of an unchanged `class`), about 955 ms of serialization per round | facts compared as data (`same` in `src/stable.ts`), the full read's facts count as delivered, re-read records keep their place (`applyFacts`) | no frame over 25 ms and no DOM change in 70 s |
| Board columns and the list windowed their rows: each scroll event created, measured and re-placed cards, and corrected estimated heights mid-scroll | sprint board drag p95 42 ms, 7 frames over 50 ms, 516 DOM changes; list wheel 26 of 151 frames dropped | rows in normal flow (`RowList` in `src/kit.tsx`) | drag p95 18 ms, wheel 0–2 dropped frames, no DOM change and ~0 ms of handlers while scrolling, also with 200 cards |
| A streamed update re-ran every row of a long worker feed: thousands of `JSON.parse` errors thrown in `displayStep`, every step's presentation rebuilt, a new entry object and a woken memo for each of 1,500 rows | each update a 60–77 ms frame while scrolling (8 long frames per wheel pass); 46 ms average, 84 ms worst per update after the first part of the fix | non-object text skips `JSON.parse`; `feedOf` hands back unchanged entries; rows read only their own entry; per-record caches; the route is parsed once per address | 10 ms average, 18 ms worst per update; no long frame while wheeling |

After, in the same run: the sidebar, sprint plan list, Graph pan, git history, the review diff, the terminal and the code tree stay at p95 17–19 ms with no frame over 50 ms, as they did before. Not yet at target, and held by `KNOWN`:

- The first scrollbar jump to the far end of a 70,000–200,000 px history pays one 88–155 ms frame painting it, with or without compositing; later drags and the wheel are on time. Letting the engine skip off-screen rows (`content-visibility`) made it much worse (p95 74 ms, 122 long frames in the worker feed), because the feed's scroll owner measures rows. The 10,000-event target's viewport-bounded DOM is not built: a conversation renders every row.
- The code editor (CodeMirror) renders and measures what each scroll brings into view inside the scroll event: wheel p95 20–22 ms with 4–5 % of frames late, drag 13–49 % late, handlers up to 24 ms, the same before and after. Parsing the whole file ahead in small steps did not change it and was not kept.
- With an update every 400 ms the 1,500-note feed still drops 4–6 % of frames, and an update takes 10–18 ms, above the 8 ms limit.

The Tauri window on the owner's NVIDIA GPU, a touchpad, and Wayland were not measured.

### Earlier history while scrolling up, recorded

`node packages/workspace-ui/test/scroll-perf.mjs <label> earlier` opens the paged conversation (2,400 more entries, 40 per page) and Backend Dev's feed (3,000 notes, 200 per machine page) of `earlier` in `test/layout-fit-fixture.tsx`, each page answered after 250 ms, and climbs each feed for 40 s at 24 px a frame by script (`steady`) and for 16 s with the real wheel through X (`wheel`), in the same container as above. It records how many pixels of drawn rows were still above the reader when a read was asked for, how far the row the reader looks at moved when rows went in above it (sampled after each painted frame), frames over 32 and 50 ms, time spent waiting at the very top, and rows drawn again. Its limits (0–1 px, no frame over 32 ms) are not met yet under the wheel, and the run says so. Measured 2026-11-25/26 on a shared host (load average 2–12; frame figures vary between runs):

| | Before | After |
|---|---|---|
| Conversation, steady: row movement at a page | 24–48 px every page (the frame's scroll undone) | 0 px |
| Conversation, steady: frames over 32 / 50 ms | 159 / 24, worst 231 ms | 13–25 / 1–6, worst 52–94 ms |
| Conversation, wheel: row movement | 13–35 px a page, once 5,483 px | at most one notch's step (up to 36 px against the frames around it), no page-sized jump |
| Worker feed, steady: row movement | 1,652 px (a page painted a frame before it was corrected) | 0 px |
| Worker feed, wheel: row movement | 3,386 px | up to 25 px |
| Read asked for, px of rows above the reader | 570–596 (viewport 530) | 483–528 (one viewport), never in the middle |
| A page put in (the store and screens taking it) | 41–171 ms | 15–26 ms (loading state 3–7 ms) |

Causes: the reading anchor was held against the viewport, so an anchor remembered before the engine reported the frame's scroll undid that scroll; held worker rows drawn from inside the ResizeObserver callback were painted a frame before correction; every row of the conversation read the whole timeline map and the session model, so each publish evaluated every row; and in WebKitGTK, which has no `overflow-anchor`, every written scroll position stopped the wheel's scroll animation, and one written while it ran was sometimes undone by it. Now each row reads only its own entry (`src/row-slots.ts`), the anchor is held in content coordinates and restored in the same task as the change (`src/follow.ts`), earlier rows take their height from a reserve above them (`FollowEdge`) and are drawn in budgeted steps (`createRevealer` in `src/edge-pager.ts`), and the position is written only when the reserve is grown with no wheel or touch scroll running. A skeleton background drawn down the reserve's whole height doubled the frame p95 and was not kept. Still open: a page under a fast wheel still costs some frames of 33–55 ms, and a continuous wheel climb faster than the reserve lasts waits up to about 0.5 s at its top. Not measured: the Tauri window, a touchpad, kinetic scrolling and the real port's own projection cost per publish.

## Board update latency: fake-transport baseline

Run `timeout --kill-after=5s 90s npm --prefix packages/workspace-ui test -- test/latency-baseline.test.tsx` from the repository root. The fixture mounts the Workspace board in jsdom with the real UI port and store, a scripted transport, and a monotonic virtual clock. It measures the board after automatic card flights were removed. The Start and invalidation cases use a scripted snapshot reply; the delta case seeds a native board and sends a contiguous event for one task. Time zero is the click or delivery of the fake event. There is no service commit clock: the pushed change is prepared and delivered in the same virtual instant.

| Scenario | Pending DOM / first frame sample | Start RPC reply | Board read start → reply | Confirmed destination DOM | First / second confirmed frame sample |
|---|---:|---:|---:|---:|---:|
| Owner clicks Start | 0 / 16 ms | 120 ms | 120 → 160 ms | 160 ms | 176 / 192 ms |
| Generic project invalidation, leading event | — | — | 0 → 40 ms | Unchanged control | — |
| Generic project invalidation, 100 ms after the leading event | — | — | 150 → 190 ms | 190 ms | 204 / 220 ms |
| Contiguous native delta, 100 ms after a leading invalidation | — | — | No additional board read | 0 ms | 12 / 28 ms |

The 120 ms RPC and 40 ms snapshot delays are fixture inputs, not service measurements. Start clears its pending label at the reply while the card is still in To do; the later confirmed read moves it into Work. The fixture checks the destination and one non-hidden card at installation and again on two consecutive synthetic frame callbacks. These callbacks are **not paints**, and 0 virtual ms means no simulated wait, not zero CPU time. The fixture did not measure compositor paint, layout or animation on a real display, the prior flight build in an A/B, or installed-app latency. It also does not measure detailed history, Git, decision-body enrichment, durable writes or native engine delivery.

**Foreground refresh.** The trailing event was still on the old placement at 149 ms, and the read began at 150 ms: the residual of the per-project foreground coalescing gap in [the store](../../packages/workspace-ui/src/store.ts), 250 ms minus 100 ms. Before the gap was per project and 250 ms, the same fixture measured the read at 1,900 ms and the confirmed card at 1,940 ms (a 2,000 ms gap). The timer contribution is now nominally 0–250 ms for a foreground project invalidation, separate from read or queue time. The leading event and the contiguous delta pay no wait.

The foreground table does not include the service's durable outbox reads. Those
reads no longer wait for a shared polling round to finish; one slow project can
still delay its own reader.

A confirmed native history read carries its project snapshot watermark. A later
task delta covered by that same generation and watermark needs no repeat
history request. The board can reuse that execution's revision-verified
question cards when the confirmed history also covers the board position.
Native task deltas may also include a bounded history head. It carries the
committed source position for the task's bound display session. The service
looks up heads for at most 64 changed tasks in the same projection snapshot,
using the session end indexes. The head contains no transcript or question
content. On the same execution and generation, a repeated head that confirms
there are no questions can keep an already confirmed empty decision set and
skip the conversation read. A newer head starts the visible tail read
alongside board projection, with the usual decision revision checks. When the
running state stays stable and the heads confirm there are no questions,
additional heads within 120 ms of the leading read share the next read. If the
head is missing, the conversation follows the regular read path.

The UI drains buffered native changes in sequence. Successive updates to a
running execution can share a projection when they differ only in version and
confirmation time. Insertions, removals and changes to task state stay
separate during coalescing. A gap, invalidation or conflicting version requests a
fresh board. The confirmed conversation and its decision cards can be reused
while their inputs are unchanged. When a visible running conversation confirms
the same decision revision on its next history read, the board can keep those
cards without another decisions request. The independent read still follows a
change, an incomplete history read or a view that closes during the check.

An ordered history update for a confirmed execution can update that
conversation directly. It uses the installed project version and execution
identity and preserves the separately loaded worker and owner facts. A
matching conversation can also be applied after a pending coherent board read
without a service request.

## Native delta broadcast diagnostic

No-paid debug builds ran the same disposable single-project workload on ext4
HDD and NVMe (Intel Core i5-14600K, Linux 7.0.0-43, pinned Rust 1.99.1).
Each run and medium excluded one unobserved control and one observed warmup,
then measured five projects targeting 80 outbox rows each. Totals of 398 rows
include one complete 78-row fixture, not missing observations. The archived
comparison build used an all-project polling round; the three runs with
independent readers used the same 25 ms coalescing interval. Times are
nearest-rank p50 / p95 in milliseconds, from the return of the source SQLite
commit to the service broadcast that was matched to the delivered
`native_delta`. The workload does not include transport or rendering.

| Medium | Distribution | Archived comparison p50 / p95 (n) | Initial 25 ms p50 / p95 (n) | Repeat 25 ms p50 / p95 (n) | Final 25 ms p50 / p95 (n) |
| --- | --- | ---: | ---: | ---: | ---: |
| HDD | Emitted task change | 46.607 / 186.227 (84) | 1.569 / 2.449 (195) | 1.450 / 2.448 (194) | 1.419 / 2.154 (195) |
| HDD | Source outbox row | 130.176 / 232.146 (400) | 1.561 / 2.441 (400) | 1.450 / 2.448 (398) | 1.403 / 2.144 (400) |
| NVMe | Emitted task change | 39.278 / 237.452 (18) | 6.611 / 19.123 (85) | 6.553 / 19.927 (84) | 7.964 / 25.146 (105) |
| NVMe | Source outbox row | 138.243 / 243.700 (400) | 12.838 / 25.684 (400) | 12.335 / 24.871 (398) | 13.022 / 25.781 (398) |

A batch may emit only the newest version of a task. The emitted-change
distribution counts only those versions; the source-row distribution uses
each committed row and the broadcast covering its sequence. Their populations
are not interchangeable, and small emitted-change samples move with batching
and timer phase. A WAL reader can sometimes publish before a writer records
its commit return; the probe retains that ordering as a signed sample.
These are diagnostic measurements on disposable stores, not a delivery
deadline or a performance claim for external writers, installed builds,
large projects, concurrent projects or the UI. See the
[focused no-paid checks](../project/verification.md#native-delta-notification-checks).

## Deferred display batch diagnostic

[measured] The same debug test submitted 256 synthetic 1 KiB display rows at
4 ms intervals to disposable NVMe stores. It matched every row to its exact
transaction's commit return and measured the time spent waiting to enter its
write body. The second run of each variant started with a 180 ms writer job
in progress. Times are nearest-rank p50 / p95 in milliseconds. WAL growth is
the increase in allocated file length during the sample.

| Batch policy | Writer at start | First commit ms | Submit to commit ms | Submit to body ms | Transactions | WAL growth bytes |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 250 ms | Available | 254.437 | 132.833 / 246.327 | 130.679 / 242.384 | 5 | 593,280 |
| 40 ms with immediate first fragment | Available | 0.561 | 24.616 / 42.011 | 22.826 / 40.263 | 27 | 1,277,200 |
| 250 ms | Held | 254.269 | 132.774 / 246.190 | 130.653 / 242.335 | 5 | 593,280 |
| 40 ms with immediate first fragment | Held | 184.238 | 25.539 / 135.515 | 24.737 / 132.622 | 23 | 1,157,720 |

At this input cadence the available writer used 5.4 times as many transactions
and approximately twice the WAL growth. A held writer still delays the first
fragment. The diagnostic excludes engine delivery and window rendering.

## Returning to a task or attachment

A started task's initial attachment references stay in memory for up to 32
executions per Workspace store. Editing an unstarted draft still reads its
current files. Reopening a file can use the window's existing bounded cache of
attachment bodies by digest. Opening an uncached file reads its bytes on demand.

On 2026-11-27 a private 1280 × 800 Chromium/Xvfb fixture opened two working
tasks, switched between two workers, and opened the same text attachment twice.
The scripted port delayed attachment replies by 25 ms. Each build ran the same
eight actions in six fresh page sessions. Times below are from the DOM click
to the second animation frame showing the destination. With six observations,
the empirical p95 is the longest observed time.

| Action | Before median / p95 (ms) | After median / p95 (ms) | File reads across six actions, before → after |
| --- | ---: | ---: | --- |
| Select a worker for the first time | 23.5 / 25.0 | 23.8 / 30.5 | 0 → 0 |
| Return to a worker | 32.1 / 32.4 | 32.5 / 32.9 | 0 → 0 |
| Open another task with a saved file | 49.5 / 50.1 | 49.6 / 50.3 | 6 lists → 6 lists |
| Return to the previous task | 48.9 / 49.4 | 32.3 / 32.9 | 6 lists → 0 |
| Open the file for the first time | 49.4 / 49.9 | 49.3 / 49.8 | 6 bodies → 6 bodies |
| Reopen the same file | 45.3 / 46.1 | 28.9 / 29.6 | 6 bodies → 0 |

Each task switch also invoked the scripted port's project-facts query twice in
both builds. The worker selections used records already loaded in the task.
The fixture did not measure desktop IPC, compositor paint, Android, or upstream
service request counts.

## Delivery to an open native conversation

When the service advertises `native.history.follow` and the transport implements
it, opening a conversation starts a private subscription for that project, task,
and execution. Leaving the conversation releases the subscription. Returning can
resume at the last confirmed cursor for the same generation. The client applies
a page once the installed board covers its sequence and the decision revision
matches. A cursor gap, an overrun, or a disconnected stream triggers the
existing paged history read. A transport without the capability uses paged
history throughout.

The rendered desktop comparison uses a disposable project, the same scripted
peer, and an authenticated private X display for each trial. It brackets
peer-emission-to-visible latency between the last negative and first positive
screen captures, verifies which wire message supplied the visible row, and
counts history, detail and full refresh requests over the same observation
window. A separately linked service can count SQLite statement starts and rows
for all its connections and threads during that window.

On 2026-11-27, twelve rotating three-way trials used the original Dev build,
a build with the new capability suppressed, and that same build with private
delivery enabled. All 36 observations used the same peer, observer and
1440 × 900 X display. Each trace identified the fragment's execution and
delivery source. Times below are peer emission to the first visible frame.
With twelve observations per arm, the empirical p95 is the longest observation.

| Delivery | Median interval (ms) | p95 interval (ms) | History RPCs/s | Detail RPCs/s |
| --- | ---: | ---: | ---: | ---: |
| Original Dev build | 95.2–117.1 | 162.7–174.7 | 1.86 | 4.31 |
| Current build, paged | 86.9–101.4 | 161.3–177.3 | 1.54 | 3.18 |
| Current build, private stream | 68.1–80.5 | 93.8–113.1 | 0 | 3.07 |

The original-to-stream median speedup was bounded at 1.18–1.72×, below the
2.5× target. All arms recorded zero full refreshes during observation. The
twelve private views opened twelve subscriptions and received 65 pages
containing 84 rows in 87,656 bytes. The median time from peer emission to
delivery was 61.9 ms on the original build, 31.7 ms with current paging and
19.3 ms with the stream. From delivery to the end of the first positive
capture, the corresponding medians were 45.5, 61.2 and 59.0 ms. These
component medians are calculated independently across trials.

Six additional paired trials counted SQL on the current service. Paged
delivery executed 17,535 read-only result statements in 17.350 s (1,010.65/s).
Private delivery executed 18,111 in 18.676 s (969.76/s). The average number
of such statements per trial increased 3.3%, while the rate fell 4.0%.
All SQL statement starts per second decreased from 1,900.90 to 1,815.24.
The six private streams reported 37 history projections and 37 decision
projections through their last observed frames. SQL counters cover every
service connection within the measured windows. SQL counts for the original
archived Dev executable were unavailable.

The measured desktop and service SHA-256 prefixes were `517cd813c5d1` and
`02d3dd2f03ed`. The SQL-counted service was `7af9a08162de`. Median SQL
read statements per observation were 2,928 with paging and 2,896.5 with the
stream. A later first-view change prevents pending controls from entering the
DOM before the conversation's decision revision is confirmed. The timings
above belong to the earlier identified desktop. The paired phone transport
continues to read history in pages.

A separate trace on the same desktop placed the covering board delta 11.1 ms
after peer emission, the private page at 12.0 ms, insertion of the text into
the DOM at 37.9–40.3 ms and its first positive screen capture at 63.2–66.3 ms.
In a second trace on a desktop with additional JavaScript timing marks, the
page reached the service socket observer at 9.2 ms and the UI callback at
29.1–32.0 ms. The client held the complete batch for 22 ms until the matching
board was installed. A separate replay showed tool rows and a changed decision
revision in the marker batch. The DOM contained the instrumented trial's text
at 68.1–71.0 ms, and the first positive capture ended at 90.4 ms. These are
individual traces, separate from the comparison above.
