# Kanso: Architecture & Implementation Plan

Kanso is a single-user, keyboard-driven terminal cockpit that puts Jira tickets, their GitLab merge requests and Claude Code sessions on one Kanban board.

This document covers crate selection, module layout, the concurrency model, the Claude/worktree launch flow, and a milestone plan that gets a usable vertical slice running early.

---

## 1. Guiding decisions

| Decision | Choice | Why |
|---|---|---|
| Architecture | Elm-style (TEA): `Msg -> update(&mut State) -> Vec<Cmd>`, pure `view(&State)` | Deterministic, testable without a terminal, trivial to reason about which code may block |
| Async | One tokio runtime; the UI loop is a single task that never awaits network or disk | Keeps input latency bounded by render time, not by I/O |
| Git | Shell out to the `git` binary with `tokio::process` | Worktrees, hooks, credential helpers, SSH config and signing all behave exactly like the user's own `git`; libgit2 worktree support is incomplete and gix is still maturing there |
| Claude | Launch the real `claude` CLI; never embed it in a pseudo-terminal | Claude Code is itself a full TUI. Suspending Kanso (or using tmux) gives native rendering, scrollback and keybindings for free |
| Cache | SQLite (`rusqlite`, bundled) | Holds more than a snapshot: ticket-to-session mappings, sync cursors, notification dedupe |
| Config | `serde` + `toml` to load, `toml_edit` to write | Settings UI can change values without destroying the user's comments and ordering |
| Secrets | Never required in plain text: `{ env = ... }`, `{ cmd = ... }`, `{ keyring = ... }` | Config file can be committed to dotfiles safely |
| Jira flavour | Jira Cloud, REST v3 + Agile 1.0 | Matches the requirement; Server/DC can be added behind the same trait later |

---

## 2. Crate selection

Versions are the current stable releases at time of writing; pin with `cargo add` at M1.

### Core

| Purpose | Crate | Notes |
|---|---|---|
| TUI | `ratatui` 0.30 | Default `crossterm` backend feature |
| Terminal | `crossterm` 0.29, feature `event-stream` | `EventStream` gives an async `Stream` of key/mouse/resize events |
| Async runtime | `tokio` 1.x, features `rt-multi-thread, macros, sync, time, process, signal, fs` | |
| Async helpers | `tokio-util` (`CancellationToken`), `futures` (`StreamExt`) | Cancelling the input task on suspend |
| HTTP | `reqwest` 0.13, features `json, gzip, rustls` | One `Client` per service, explicit timeouts |
| Serialization | `serde`, `serde_json` | Jira/GitLab DTOs, cache rows, Claude stream-json |
| GraphQL | hand-written query strings + serde structs | Only 2-3 queries; codegen (`graphql_client`) is not worth the build complexity |
| Config read | `toml` 1.x | Typed `Config` struct via serde |
| Config write | `toml_edit` 0.25 | Format-preserving edits from the settings screen |
| Paths | `directories` 6 | XDG config/cache/state dirs |
| Errors | `thiserror` 2 (library modules), `color-eyre` (binary top level) | Typed errors in clients so the UI can say "token rejected" vs "host unreachable" |
| CLI args | `clap` 4 (derive) | `kanso`, `kanso doctor`, `kanso context PROJ-123`, `kanso config path/check` |
| Logging | `tracing`, `tracing-subscriber`, `tracing-appender` | File only (`~/.local/state/kanso/kanso.log`); stdout belongs to the TUI |
| Cache DB | `rusqlite` 0.43 (feature `bundled`) + `tokio-rusqlite` 0.10 | `tokio-rusqlite` runs the connection on its own thread and exposes async calls |
| Notifications | `notify-rust` 4 | Pure-Rust D-Bus (zbus); works with mako/dunst/swaync |
| Fuzzy search | `nucleo-matcher` 0.3 | Same matcher Helix uses; fast enough to re-filter on every keystroke |
| Text input | `tui-input` 0.15 (single line), `tui-textarea-2` 0.14 (multi-line) | The original `tui-textarea` is still pinned to ratatui 0.29 |
| Markdown | `tui-markdown` 0.3 | Ticket descriptions after ADF -> Markdown conversion |
| Time | `jiff` 1.x | Parsing Jira/GitLab timestamps, "2h ago" rendering |
| Secrets | `secrecy` 0.10, `keyring` 4 (optional cargo feature) | `SecretString` keeps tokens out of `Debug`/logs |
| Misc | `regex`, `uuid` (v4), `open` 5, `shell-words`, `once_cell`/std `LazyLock` | Ticket key matching, Claude session ids, browser opening, parsing configured commands |

### Dev / test

| Crate | Use |
|---|---|
| `insta` | Snapshot tests of rendered screens (`ratatui::backend::TestBackend`) and of the generated Claude context document |
| `wiremock` | Fake Jira and GitLab servers for client tests |
| `tempfile` | Throwaway git repos for worktree tests |
| `pretty_assertions` | Readable state diffs in `update()` tests |

Deliberately **not** used: `git2`/`gix` (see above), `figment` (one config source is enough), `portable-pty`/`tui-term` (embedding Claude in a PTY is a v2+ idea at best).

---

## 3. Project structure

Single crate to start. Module boundaries are drawn so `domain`, `jira`, `gitlab` and `store` could move into a workspace later without changes.

```
kanso/
├── Cargo.toml
├── .gitlab-ci.yml                 # fmt, clippy -D warnings, test
├── docs/PLAN.md
├── config.example.toml
└── src/
    ├── main.rs                    # clap, tracing, color-eyre, config load, hand off to app::run
    ├── cli.rs
    ├── app/
    │   ├── mod.rs                 # run(): owns Terminal, channels, the select! loop
    │   ├── state.rs               # State: all UI + data state, plain data, no handles
    │   ├── msg.rs                 # Msg enum (input actions + background results)
    │   ├── update.rs              # fn update(&mut State, Msg) -> Vec<Cmd>   (pure)
    │   ├── cmd.rs                 # Cmd enum + executor that spawns tokio tasks
    │   └── keymap.rs              # (Mode, KeyEvent) -> Option<Action>
    ├── ui/
    │   ├── mod.rs                 # fn view(&mut Frame, &State)
    │   ├── board.rs               # columns + cards
    │   ├── card.rs                # card widget with MR/session badges
    │   ├── detail.rs              # Ticket | MR | Chat tabs
    │   ├── chat.rs
    │   ├── settings.rs
    │   ├── picker.rs              # generic fuzzy list (transitions, repos, sessions)
    │   ├── statusbar.rs           # sync state, scope, errors, toasts
    │   ├── help.rs
    │   └── theme.rs
    ├── domain/
    │   ├── issue.rs               # Issue, IssueKey, StatusCategory, Person
    │   ├── mr.rs                  # MergeRequest, PipelineStatus, ApprovalState
    │   ├── board.rs               # Column definitions, grouping issues into columns
    │   ├── link.rs                # ticket <-> MR matching rules
    │   ├── filter.rs              # Scope (Mine/Team/All) + fuzzy query
    │   └── me.rs                  # Me { jira_account_id, gitlab_user_id, ... }
    ├── jira/
    │   ├── client.rs              # search, board config, transitions, comments, myself
    │   ├── dto.rs                 # raw API shapes
    │   ├── adf.rs                 # Atlassian Document Format -> Markdown
    │   └── map.rs                 # dto -> domain
    ├── gitlab/
    │   ├── client.rs              # REST: discussions, diffs; GraphQL: MR list with status
    │   ├── queries.rs             # GraphQL strings
    │   ├── dto.rs
    │   └── map.rs
    ├── sync/
    │   ├── scheduler.rs           # per-source polling tasks, backoff, manual refresh
    │   └── diff.rs                # old vs new snapshot -> ChangeEvents (feeds notifications)
    ├── store/
    │   ├── mod.rs                 # Store handle (tokio-rusqlite)
    │   └── migrations.rs
    ├── config/
    │   ├── model.rs               # Config structs + defaults
    │   ├── load.rs                # read, validate, resolve paths (~ expansion)
    │   ├── edit.rs                # toml_edit writes, atomic save, 0600 perms
    │   └── secret.rs              # SecretSource { Plain, Env, Cmd, Keyring } -> SecretString
    ├── claude/
    │   ├── context.rs             # build the ticket context markdown
    │   ├── launch.rs              # LaunchSpec, suspend vs tmux
    │   └── chat.rs                # long-lived `claude -p` stream-json process for the Chat tab
    ├── git/
    │   └── worktree.rs            # ensure_worktree(), list, remove, dirty check
    ├── term/
    │   ├── tui.rs                 # enter(), restore(), panic hook
    │   └── input.rs               # input task: EventStream -> Msg, start/stop
    └── notify.rs                  # ChangeEvent -> desktop notification
```

### Rules that keep it clean

- `domain` has no I/O and no `ratatui` imports.
- `jira`/`gitlab` depend on `domain` only through `map.rs`; DTOs never leak into `State`.
- `ui` reads `&State` and never mutates it. Anything a widget needs that is expensive (grouped columns, filtered lists) is precomputed in `update` into a view model on `State`.
- `update` is synchronous and pure: it returns `Cmd`s instead of doing work. Every user-visible behaviour can be unit tested by feeding `Msg`s and asserting on `State` and the returned `Cmd`s.

---

## 4. Domain and state model

```rust
pub struct Issue {
    pub key: IssueKey,                // "PROJ-123"
    pub summary: String,
    pub status: Status,               // id, name, category (ToDo/InProgress/Done)
    pub issue_type: String,
    pub priority: Option<String>,
    pub assignee: Option<Person>,
    pub reporter: Option<Person>,
    pub labels: Vec<String>,
    pub components: Vec<String>,
    pub team: Option<String>,
    pub sprint: Option<String>,
    pub description_md: String,       // ADF converted once at map time
    pub acceptance_criteria: Option<String>,
    pub updated: Timestamp,
    pub url: String,
}

pub struct MergeRequest {
    pub project_path: String,
    pub iid: u64,
    pub title: String,
    pub source_branch: String,
    pub draft: bool,
    pub state: MrState,               // Opened / Merged / Closed
    pub pipeline: Option<PipelineStatus>, // Running / Passed / Failed / Pending / Canceled
    pub approvals: ApprovalState,     // approved, approved_by, required_left
    pub unresolved_threads: u32,
    pub detailed_merge_status: String,// "mergeable", "conflict", "not_approved", ...
    pub author: Person,
    pub reviewers: Vec<Person>,
    pub web_url: String,
    pub updated: Timestamp,
}

pub struct State {
    pub mode: Mode,                   // Board | Detail(Tab) | Search | Picker(PickerState) | Settings | Help | Confirm(..)
    pub me: Option<Me>,
    pub issues: HashMap<IssueKey, Issue>,
    pub mrs: HashMap<MrId, MergeRequest>,
    pub links: HashMap<IssueKey, Vec<MrId>>,
    pub sessions: HashMap<IssueKey, ClaudeSession>,
    pub filter: Filter,               // scope + query
    pub board: BoardView,             // derived: columns -> Vec<IssueKey>, cursor, per-column scroll
    pub sync: SyncStatus,             // per source: last_ok, in_flight, last_error, next_due
    pub toasts: VecDeque<Toast>,
    pub dirty: bool,
    pub quit: bool,
}
```

`BoardView` is rebuilt only when `issues`, `links` or `filter` change, never per frame. The cursor is stored as `(column, IssueKey)` rather than `(column, row)` so a background refresh that reorders cards does not move the selection to a different ticket.

---

## 5. Concurrency and the event loop

### Shape

```
                      ┌────────────────────────── tokio runtime ──────────────────────────┐
 crossterm            │                                                                    │
 EventStream ──► input task ──┐                                                            │
                              │   mpsc<Msg>                                                │
 jira sync task ──────────────┤                                                            │
 gitlab sync task ────────────┼────► UI task:  select! { msg => update() -> Cmds }         │
 cmd tasks (transition,       │                 Cmds ──► executor ──► spawn task ──► Msg ──┘
   worktree, detail fetch) ───┤                 dirty + frame deadline ──► terminal.draw(view)
 claude chat reader ──────────┤
 unix signals ────────────────┘
```

- **One channel in.** Everything that can change state arrives as a `Msg` on one `mpsc::UnboundedSender<Msg>`. Volume is low (a few hundred messages per minute at most), and an unbounded sender means a background task can never block on a busy UI.
- **One owner of state.** Only the UI task holds `State` and the `Terminal`. No `Arc<Mutex<State>>`.
- **Commands out.** `update` returns `Vec<Cmd>`. The executor turns each into a `tokio::spawn` that ends by sending a result `Msg`. The executor holds cloned `reqwest` clients, the `Store` handle and the sender.

### The loop

```rust
let frame = Duration::from_millis(16);
let mut next_draw = Instant::now();

loop {
    tokio::select! {
        Some(msg) = rx.recv() => {
            handle(&mut state, msg, &exec);
            // Coalesce bursts: drain whatever is already queued before drawing.
            while let Ok(msg) = rx.try_recv() { handle(&mut state, msg, &exec); }
        }
        _ = sleep_until(next_draw), if state.dirty || state.animating() => {}
    }

    if state.quit { break; }
    if let Some(spec) = state.pending_foreground.take() {
        run_foreground(&mut terminal, &mut input, spec, &tx).await?;  // section 6
    }
    if (state.dirty || state.animating()) && Instant::now() >= next_draw {
        terminal.draw(|f| ui::view(f, &state))?;
        state.dirty = false;
        next_draw = Instant::now() + frame;
    }
}
```

Properties:

- Idle Kanso uses no CPU: nothing wakes the loop unless input or a background message arrives, or a spinner is animating.
- Drawing is capped at 60 fps, and a burst of key repeats or sync results produces one draw, not hundreds.
- `handle` must be cheap. The only non-trivial work in `update` is rebuilding `BoardView` and fuzzy filtering, both O(issues) and well under a millisecond for a few hundred tickets.

### Background work

| Task | Lifecycle | Notes |
|---|---|---|
| Input | Started at boot; stopped and restarted around foreground Claude | Owns `EventStream`, maps `Event` to `Msg::Key/Resize/Paste` |
| Jira sync | Long-lived loop | Full refresh on start and every 10 min; incremental (`updated >= last_sync - 2m`) every `jira_interval`. Manual refresh via a `Notify`. |
| GitLab sync | Long-lived loop | `gitlab_interval` normally, `gitlab_active_interval` while any linked pipeline is running/pending |
| One-shot commands | Per `Cmd` | Issue detail, comments, transitions, MR discussions, worktree creation |
| Claude chat | Per open chat | Child process; reader task streams events as `Msg::Chat(..)` |
| Signals | Long-lived | SIGTERM/SIGHUP: restore terminal and exit. SIGINT: ignored while Claude runs in the foreground, otherwise "quit" |

Sync tasks are **single-flight** (a tick that arrives while a fetch is running is dropped), apply **exponential backoff** on errors (cap 5 min), and honour `429` + `Retry-After`. Config changes reach them over a `tokio::sync::watch` channel so a saved settings screen takes effect without restart.

One-shot results carry a **generation/request id**. If the user opens ticket A, then B, the late response for A is ignored instead of overwriting B's detail pane.

### Cache and startup

1. Load config (sync, tiny).
2. Open SQLite, read the last snapshot (`issues`, `mrs`, `links`, `sessions`, `me`). This is a few ms for hundreds of rows.
3. Build `State`, draw the first frame. The board is on screen before any network call.
4. Start sync tasks; status bar shows "syncing" with the cache age.
5. Each successful sync emits `Msg::JiraSnapshot`/`Msg::GitlabSnapshot`; `update` merges, runs `sync::diff` for notifications, and emits `Cmd::Persist`.

Schema (initial):

```sql
CREATE TABLE issues   (key TEXT PRIMARY KEY, json TEXT NOT NULL, updated TEXT NOT NULL, fetched_at TEXT NOT NULL);
CREATE TABLE mrs      (id TEXT PRIMARY KEY, json TEXT NOT NULL, updated TEXT NOT NULL, fetched_at TEXT NOT NULL);
CREATE TABLE links    (issue_key TEXT, mr_id TEXT, source TEXT, PRIMARY KEY (issue_key, mr_id));
CREATE TABLE sessions (issue_key TEXT PRIMARY KEY, repo TEXT, worktree TEXT, branch TEXT,
                       claude_session_id TEXT, launcher TEXT, tmux_window TEXT,
                       created_at TEXT, last_used_at TEXT);
CREATE TABLE kv       (k TEXT PRIMARY KEY, v TEXT);           -- sync cursors, me, board config, ui prefs
CREATE TABLE notified (event_id TEXT PRIMARY KEY, at TEXT);   -- dedupe across restarts
```

Domain objects are stored as JSON blobs; only fields needed for lookup are real columns. A schema version in `PRAGMA user_version` drives migrations; on an incompatible change the cache is simply dropped and refetched (it is a cache).

---

## 6. Claude Code and worktree execution flow

### 6.1 Overview of pressing `c` on a ticket

```
c ─► resolve repo ─► ensure branch/worktree ─► build context ─► pick launcher ─► run ─► back on board
        │                 │                         │                │
   picker if        modal with live          context.md in     suspend | tmux window | tmux split
   ambiguous        git output; abort         cache dir
                    on error
```

If a session for this ticket already exists, `c` first asks **Resume / New / Cancel** (resume is the default).

### 6.2 Resolving the repository

```toml
[[repos]]
name = "api"
path = "~/Code/api"
gitlab_project = "group/api"
match = { components = ["API"], labels = ["backend"] }
default = true
```

Matching order: linked MR's project -> `match` rules -> `default` repo -> picker. The choice is remembered in `sessions.repo` for that ticket.

### 6.3 Ensuring the branch / worktree

Configured per repo or globally: `strategy = "worktree" | "checkout" | "none"`.

Branch name: the linked MR's `source_branch` if one exists (so Claude lands on the branch reviewers are commenting on), otherwise `branch_template` (default `{key}-{slug}`, slug = lowercased ASCII summary, max 40 chars). The template always contains the key, which is what makes GitLab linking work in the other direction.

Worktree strategy, all through `git -C <repo>`:

1. `git worktree list --porcelain`: if the branch is already checked out somewhere, reuse that path.
2. `git fetch origin --prune` with a 15 s timeout. Failure is a warning, not an abort.
3. Pick the base:
   - local branch exists: `git worktree add <path> <branch>`
   - only `origin/<branch>` exists: `git worktree add --track -b <branch> <path> origin/<branch>`
   - neither: `git worktree add -b <branch> <path> origin/<default>` where `<default>` comes from `git symbolic-ref refs/remotes/origin/HEAD`
4. Run the repo's `post_worktree` commands (e.g. `cp ../api/.env .env`, `composer install`) in the new path, streaming output into the modal.

Path: `worktree.root` (default `<repo-parent>/<repo>.worktrees`) + `/<branch>`.

Checkout strategy refuses to run when `git status --porcelain` is non-empty and says why.

All git calls run as one-shot `Cmd`s, so the board stays responsive while `composer install` runs; the modal shows progress and has a cancel key that kills the child.

### 6.4 Building the context

`claude::context::build(issue, mrs, discussions, comments) -> String` produces Markdown, written to `~/.cache/kanso/sessions/<KEY>/context.md`:

```markdown
# PROJ-123: Allow exporting invoices as CSV
Type: Story · Priority: High · Status: In Progress · Assignee: you
Jira: https://example.atlassian.net/browse/PROJ-123

## Description
...

## Acceptance criteria
- ...

## Merge request !482 (draft, pipeline failed, 2 unresolved threads)
Branch: PROJ-123-allow-exporting-invoices-as-csv
### Unresolved review threads
- app/Exports/InvoiceCsv.php:41 (reviewer): "This loads every invoice into memory..."
- ...
### Failed jobs
- phpunit: tests/Feature/InvoiceExportTest.php ...

## Recent Jira comments
- ...
```

Acceptance criteria come from a configured custom field when set, otherwise from a `Acceptance criteria` heading in the description. Sections are truncated to a configurable budget (default ~12k characters) so a ticket with 200 comments does not flood the prompt. `kanso context PROJ-123` prints the same document for debugging.

### 6.5 The `claude` command line

```
claude \
  --session-id <uuid>              # new session: Kanso generates and stores the uuid
  --name "PROJ-123 <summary>"      # readable in `claude --resume` pickers
  --append-system-prompt-file ~/.cache/kanso/sessions/PROJ-123/context.md \
  <extra_args from config> \
  "<initial_prompt rendered from template>"
```

Resume: `claude --resume <uuid>` (no context re-injection; the session already has it).

The default `initial_prompt` template is short and visible to the user, e.g. *"We're working on {key}: {summary}. Read the ticket context in your system prompt, check the current state of the branch, and propose a plan before changing code."* The large context goes through the system-prompt file so it does not fill the visible conversation.

Kanso runs the command with `cwd = worktree path` and adds `KANSO_TICKET=PROJ-123` to the environment so user-level Claude hooks can recognise Kanso sessions.

Claude Code's own `--worktree/--tmux` flags are intentionally not used: Kanso needs deterministic branch names and paths that it can map back to tickets and MRs.

### 6.6 Launcher selection

`claude.launcher = "auto" | "suspend" | "tmux-window" | "tmux-split"`; `auto` = `tmux-window` when `$TMUX` is set, otherwise `suspend`.

#### Suspend (works everywhere)

The critical detail is that **nothing in Kanso may read stdin while Claude runs**, and the terminal must be returned to cooked mode before the child starts.

```rust
async fn run_foreground(term: &mut Tui, input: &mut InputTask, spec: LaunchSpec, tx: &Sender<Msg>) -> Result<()> {
    // 1. Stop reading input. Cancel the input task and await it, so the
    //    EventStream (and its internal reader thread) is dropped before the
    //    child exists. Otherwise the first keystrokes typed into Claude
    //    can be swallowed by Kanso.
    input.stop().await;

    // 2. Hand the terminal back.
    term::restore()?;   // disable bracketed paste + mouse capture, LeaveAlternateScreen,
                        // show cursor, disable_raw_mode, flush

    // 3. Run Claude with inherited stdio, in the same process group, so it
    //    owns the tty like any foreground program. SIGINT is ignored by
    //    Kanso for the duration (signal task checks `state.suspended`),
    //    so a Ctrl-C during Claude's startup/shutdown window cannot kill Kanso.
    let status = tokio::process::Command::new(&spec.program)
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .envs(&spec.env)
        .stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit())
        .status()
        .await;

    // 4. Take the terminal back and force a full repaint: ratatui's
    //    double buffer still holds the pre-suspend frame, and the
    //    screen now contains Claude's output.
    term::enter()?;     // enable_raw_mode, EnterAlternateScreen, mouse/paste on, hide cursor
    term.clear()?;

    // 5. Resume input with a fresh EventStream and report back.
    input.start(tx.clone());
    tx.send(Msg::ClaudeExited { key: spec.key, status: status.map(|s| s.code()) })?;
    Ok(())
}
```

Sync tasks keep running while Claude is in the foreground; their messages queue in the channel and are applied on return, so the board is fresh the moment Claude exits. Notifications still fire during suspension (useful: "pipeline failed" while you are in Claude).

Safety nets in `term::tui`:

- A panic hook that calls `restore()` before printing the color-eyre report.
- `restore()` is idempotent and also runs from a `Drop` guard and on SIGTERM/SIGHUP.
- Kanso can be suspended itself with `Ctrl-z` (restore, `raise(SIGTSTP)`, re-enter on `SIGCONT`) for parity with other TUIs.

#### tmux window / split

No terminal juggling: Kanso stays on screen and Claude opens next to it.

```
tmux new-window -P -F '#{window_id}' -n PROJ-123 -c <worktree> -e KANSO_TICKET=PROJ-123 \
     claude --session-id ... --name "PROJ-123 <summary>" --append-system-prompt-file ... "<prompt>"
# tmux-split: tmux split-window -h -P -F '#{pane_id}' -c <worktree> ...
```

- The returned window/pane id is stored in `sessions.tmux_window`. Pressing `c` again first checks `tmux list-windows -a -F '#{window_id}'`; if the window is alive, Kanso runs `tmux select-window -t <id>` instead of starting a second Claude on the same session.
- Arguments are passed as separate argv entries (tmux 3.x execs them directly without a shell), so ticket summaries with quotes cannot break or inject into the command line.
- A card badge shows a live session; the GitLab/Jira poller also checks the stored tmux ids so the badge clears when the window closes.

### 6.7 Chat inside Kanso (Detail -> Chat tab)

For "talk to Claude about this ticket/MR" without leaving the board:

```
claude -p --input-format stream-json --output-format stream-json --verbose \
       --session-id <uuid> | --resume <uuid> \
       --append-system-prompt-file <context.md> \
       --permission-mode plan
```

- One long-lived child per open chat; Kanso writes user messages as JSON lines to stdin and a reader task parses stdout events into `Msg::Chat(ChatEvent)` (assistant text deltas, tool use summaries, end of turn).
- `--permission-mode plan` keeps chat read-only, so no permission prompt ever needs answering from inside Kanso.
- It uses the **same session id** as the interactive launcher. Pressing `C` in the chat closes the chat process and opens the interactive session with `--resume`, carrying the whole conversation into a full Claude Code session. Kanso never runs two processes on one session id at the same time.
- MR context for chat additionally includes the diff summary (files + line counts) and unresolved threads; Claude can run `git diff origin/<default>...` in the worktree for details.

---

## 7. Jira and GitLab integration details

### Jira (Cloud, REST v3 + Agile 1.0)

| Need | Endpoint |
|---|---|
| Me | `GET /rest/api/3/myself` |
| Board columns -> statuses | `GET /rest/agile/1.0/board/{id}/configuration` (default column mapping) |
| Active sprint | `GET /rest/agile/1.0/board/{id}/sprint?state=active` |
| Issues | `GET /rest/api/3/search/jql` with `nextPageToken` pagination and an explicit `fields=` list |
| Detail extras | `GET /rest/api/3/issue/{key}?fields=...&expand=renderedFields`, `GET .../comment` |
| Transitions | `GET` + `POST /rest/api/3/issue/{key}/transitions` |
| Fields discovery (team, acceptance criteria) | `GET /rest/api/3/field` |

- Auth: Basic `email:api_token`.
- JQL is built from config: `project = X [AND sprint in openSprints()] [AND <team_field> = <team>] [AND <jql_extra>]`, ordered by board rank.
- Board columns default to the board configuration; `[[jira.columns]]` overrides names/status groupings.
- Descriptions are ADF; `jira/adf.rs` converts the common nodes (paragraph, heading, lists, code, mention, link, table as plain rows) to Markdown and falls back to text for unknown nodes. Covered by snapshot tests on real fixture JSON.
- Transitions are applied **optimistically**: the card moves immediately, and if the POST fails it snaps back with a toast. Transitions with required screens/fields open the issue in the browser instead (detected from the transition's `hasScreen`/`fields`).

### GitLab

| Need | How |
|---|---|
| Me | `GET /api/v4/user` |
| MRs for the board | GraphQL per configured project: `mergeRequests(state: opened, updatedAfter:)` + recently merged, selecting `iid title sourceBranch draft state detailedMergeStatus approved approvedBy approvalsLeft headPipeline { status } resolvableDiscussionsCount resolvedDiscussionsCount author reviewers webUrl updatedAt` |
| MRs that need my review | GraphQL `currentUser { reviewRequestedMergeRequests(state: opened) }` |
| Detail: threads | REST `GET /projects/:id/merge_requests/:iid/discussions` (positions give file:line) |
| Detail: failed jobs | REST `GET /projects/:id/pipelines/:pid/jobs?scope=failed`, optional trace tail |

Linking a ticket to MRs (`domain/link.rs`), first match wins per source, all sources are recorded:

1. `source_branch` matches the key regex (`(?i)\b([A-Z][A-Z0-9]+-\d+)\b`, configurable).
2. MR title contains the key.
3. MR description contains the key.
4. (Optional, later) Jira remote links / development panel.

Only keys that exist on the board are linked, so `UTF-8` in a branch name is not mistaken for a ticket.

Card badges (one line under the summary):

```
 PROJ-123  Allow exporting invoices as CSV
 !482 ✓ pipeline  ✔ 1/2  💬 2  DRAFT  ◆
```

Pipeline icon colour by status, approvals as given/required, unresolved thread count, draft flag, `◆` = Claude session exists (bright when a tmux window is live). Glyphs fall back to ASCII via `ui.ascii = true`.

---

## 8. Configuration

`~/.config/kanso/config.toml` (overridable with `--config` / `KANSO_CONFIG`):

```toml
[jira]
host = "https://example.atlassian.net"
email = "you@example.com"
token = { env = "KANSO_JIRA_TOKEN" }     # or { cmd = "pass show jira" }, { keyring = "kanso-jira" }, "plain"
board_id = 42
project = "PROJ"
team = "Platform"                        # optional, resolved to the Team custom field
only_active_sprint = true
jql_extra = ""
acceptance_criteria_field = ""           # e.g. "customfield_10050"; empty = parse description

# Optional override of the board's own columns
# [[jira.columns]]
# name = "In Review"
# statuses = ["In Review", "Code Review"]

[gitlab]
host = "https://gitlab.example.com"
token = { env = "KANSO_GITLAB_TOKEN" }
key_pattern = '(?i)\b([A-Z][A-Z0-9]+-\d+)\b'

[[repos]]
name = "api"
path = "~/Code/api"
gitlab_project = "group/api"
match = { components = ["API"] }
default = true
post_worktree = ["cp ../api/.env .env"]

[worktree]
strategy = "worktree"                    # worktree | checkout | none
root = ""                                # empty = <repo-parent>/<repo>.worktrees
branch_template = "{key}-{slug}"

[claude]
binary = "claude"
launcher = "auto"                        # auto | suspend | tmux-window | tmux-split
extra_args = []
initial_prompt = "We're working on {key}: {summary}. Read the ticket context in your system prompt, check the branch state and propose a plan before changing code."
context_budget_chars = 12000

[sync]
jira_interval_secs = 60
gitlab_interval_secs = 30
gitlab_active_interval_secs = 10

[notifications]
enabled = true
events = ["pipeline_failed", "pipeline_passed", "mr_approved", "new_thread", "review_requested", "assigned_to_me", "status_changed_by_other"]

[ui]
default_scope = "mine"                   # mine | team | all
ascii = false
```

### Settings screen (`s`)

- Sections: Jira, GitLab, Repos, Worktree, Claude, Sync, Notifications, UI.
- Each field is a typed form row (text, number, toggle, enum, list, secret source).
- **Discovery helpers** that turn config into picking instead of typing: board picker (`GET /rest/agile/1.0/board?projectKeyOrId=`), team picker (distinct values of the Team field on recent issues), GitLab project picker (`/projects?membership=true&search=`), repo path picker that validates it is a git repo.
- **Test connection** per service calls `/myself` and `/user` and shows the result inline.
- Save: `toml_edit` updates only the changed keys, writes to a temp file, `fsync`, `rename`, `chmod 600`. Then the new config is broadcast over the `watch` channel; clients and sync tasks rebuild themselves.
- First run with no config opens the settings screen as an onboarding wizard (Jira -> GitLab -> one repo -> done).
- Secrets entered in the UI are written as `{ keyring = ... }` when the keyring feature is available, otherwise the user chooses env/cmd/plain with a warning on plain.

### Notifications

`sync::diff` compares the previous and new snapshots and emits `ChangeEvent`s with stable ids (e.g. `pipeline_failed:group/api!482:<pipeline_id>`). Only events about **me** qualify: my tickets, MRs I authored or review, things assigned to me. Each id is inserted into `notified`, so restarts never repeat a notification. The first sync after startup only seeds state and never notifies. Notifications use `notify-rust` with an app name of `kanso` and urgency `critical` for failed pipelines.

---

## 9. Keybindings (initial)

| Key | Board | Detail |
|---|---|---|
| `h j k l` / arrows | move between columns / cards | scroll / switch tabs |
| `g` / `G` | first / last card | top / bottom |
| `Enter` | open detail | |
| `p` | toggle preview pane | |
| `Tab` | | cycle Ticket / MR / Chat |
| `/` | fuzzy filter (key, summary, labels, assignee) | |
| `m` | cycle scope Mine -> Team -> All | |
| `t` | transition picker | transition picker |
| `H` / `L` | move card to previous / next column (transition) | |
| `c` | launch / resume Claude for this ticket | same |
| `C` | | from Chat: continue in full Claude session |
| `a` | | focus chat input |
| `w` | ensure worktree only (no Claude) | |
| `o` / `O` | open Jira / MR in browser | same |
| `y` | copy key (OSC 52) | copy key |
| `r` | refresh now | refresh this ticket |
| `s` | settings | |
| `?` | help overlay | |
| `q` / `Esc` | quit | back |

Bindings live in `keymap.rs` as data so they can become configurable in M5.

---

## 10. Milestones

Every milestone ends with: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` green, a short demo in the README, and a push to `origin`. Inside a milestone, commit and push after each numbered step that leaves the app working.

### M1: Read-only board, cached (the vertical slice)

1. `cargo init`, dependencies, `.gitlab-ci.yml` (fmt, clippy, test), `config.example.toml`.
2. `config` load with secret resolution (`env` + `plain` first), `kanso config path/check`.
3. `term::tui` init/restore + panic hook; empty app loop with `q` to quit.
4. Jira client: `myself`, board configuration, `search/jql` with pagination; ADF -> Markdown (paragraphs/lists/code at first).
5. Domain mapping + `BoardView` grouping; board rendering with `h/j/k/l`, `g/G`, selection that survives refreshes.
6. Detail preview pane (`p`) and full detail (`Enter`) showing description.
7. SQLite store: snapshot load on startup, persist after sync; background Jira sync task with status bar and manual `r`.

**Done when:** `kanso` shows my real board from cache in under 100 ms, refreshes in the background, and never freezes while the network is slow (test with a throttled/blocked host).

**Tests:** `update()` navigation tests; `insta` snapshots of board + detail with `TestBackend`; `wiremock` tests for search pagination and 401 handling; ADF fixtures.

### M2: Claude launcher + worktrees

1. Repo resolution from `[[repos]]` + picker widget.
2. `git::worktree::ensure` with all three base cases; integration tests against a temp repo with a bare "origin".
3. Context builder (ticket only for now) + `kanso context KEY`.
4. Suspend launcher: input task stop/start, restore/enter, SIGINT handling, `ClaudeExited` message.
5. tmux launcher (window + split), live-window detection, `select-window` on re-launch.
6. `sessions` table, Resume/New prompt, `◆` badge.
7. `w` (worktree only), `o` (open in browser).

**Done when:** `c` on a ticket lands in Claude Code in the right worktree with the ticket context, and exiting Claude returns to an intact, already-refreshed board. Same flow works inside tmux without suspending.

**Tests:** worktree integration tests; snapshot of generated context; a `LaunchSpec` builder test (argv exact, no shell); manual checklist for terminal restore (Ctrl-C in Claude, Claude crash, resize while suspended, kill Kanso with SIGTERM while suspended).

### M3: GitLab merge requests

Status: done. Beyond the steps below, links also come from Jira's development panel (dev-status API), and merge requests it references in unwatched projects are fetched by iid.

1. GitLab client: `/user`, GraphQL MR list per project, review-requested query.
2. Linking rules + tests (branch/title/description, false-positive guard).
3. Card badges; adaptive polling interval while pipelines run.
4. Detail MR tab: status, approvals, unresolved threads with file:line, failed jobs.
5. MR feedback (unresolved threads + failed jobs) added to the Claude context; branch selection prefers the MR's source branch.
6. `O` opens the MR.

**Done when:** every ticket with an MR shows correct pipeline/approval/draft/thread state within one poll of a change on GitLab, and launching Claude on a ticket with review comments puts those comments in front of Claude.

**Tests:** `wiremock` GraphQL fixtures; link matcher unit tests; card snapshots for every badge combination.

### M4: Acting on tickets + in-TUI chat

Status: done. Differences from the steps below: scope cycles Mine + unassigned / Mine / All with a separate team toggle (`S`); the chat is a pane beside the board or in the merge request panel rather than a tab, opened with `a`, and continues in Claude Code with `Ctrl-o` (a plain `C` would be typed into its input); errors show as notices in the status bar and in the place that failed to load, and every one is logged.

1. Transitions: picker (`t`) and `H/L`, optimistic update with rollback, screen-required fallback to browser.
2. `/` fuzzy filter with `nucleo-matcher`; `m` scope cycling (Mine/Team/All) with team resolved from config.
3. Jira comments in detail view.
4. Chat tab: `claude -p` stream-json process, streaming render, input box, `C` to continue interactively.
5. Generation ids on all detail fetches; toasts for errors.

**Done when:** a normal day (pick ticket, move to In Progress, work with Claude, ask Claude about review comments, move to In Review) needs no browser.

**Tests:** transition rollback test; filter tests; chat event parser tests against recorded stream-json output.

### M5: Settings UI, notifications, polish

Status: done. Differences from the steps below: the settings screen is a view (Alt+3) next to the first-run wizard, not the wizard itself; its discovery picker is the board (Jira's board list), and the team, GitLab projects and repos are still typed or added from `c`. Saved settings that Kanso sets up at start (sites, tokens, board, sync intervals, colors) apply after a restart instead of being broadcast to the running clients; the rest apply right away. A token typed there goes to the keyring. "Reviews" is a section of the Merge requests view. The theme follows Omarchy or the terminal rather than a light/dark switch; ASCII mode is `ui.ascii`.

1. Settings screen with `toml_edit` round-trip tests (comments preserved), test-connection buttons, discovery pickers.
2. First-run onboarding wizard.
3. `keyring` and `cmd` secret sources.
4. `sync::diff` + `notified` table + `notify-rust`; seeding on first sync; per-event toggles.
5. "Reviews" view: MRs where I am a requested reviewer.
6. Help overlay, configurable keymap, theme (light/dark, ASCII mode), `Ctrl-z` self-suspend.
7. `kanso doctor` (checks config, tokens, `git`, `claude`, `tmux`, notification daemon).
8. Packaging: `cargo install --git`, an Arch `PKGBUILD`, release builds in CI.

**Done when:** a fresh machine goes from `kanso` (no config) to a working board via the wizard without editing TOML by hand, and failed pipelines on my MRs raise a desktop notification exactly once.

---

## 11. Risks and mitigations

| Risk | Mitigation |
|---|---|
| Terminal left in raw mode after a crash | Panic hook + Drop guard + signal handling all call idempotent `restore()`; `reset` documented in README |
| Input stolen from Claude after suspend | Input task cancelled **and awaited** before spawning the child |
| Jira rate limits (Cloud) | Incremental JQL, field lists, single-flight sync, `Retry-After` backoff |
| Large boards slow to render | View model precomputed on change; only visible cards are laid out |
| Jira custom fields differ per instance (team, acceptance criteria, sprint) | Discovered via `/field` in settings and stored by id |
| Claude CLI flags change | All argv built in one `LaunchSpec` builder; `kanso doctor` checks `claude --version` and required flags |
| Two Claude processes on one session id | Session table tracks the running launcher; chat process is closed before interactive resume; tmux window reused |
| Secrets in config / logs | `SecretString`, non-plain sources, 0600 config, tracing never logs headers |
