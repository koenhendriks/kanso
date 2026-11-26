# Kanso

Terminal cockpit for Jira, GitLab merge requests and Claude Code. `docs/PLAN.md` holds the architecture and milestones.

## Architecture

Elm-style: keys and async results arrive as `Msg`, `app::update` changes `State` and returns `Cmd`s, the `Executor` (`app/cmd.rs`) runs them on tokio and answers with new `Msg`s. `ui::view` renders `&State` and nothing else. Network, disk and process work belongs in a `Cmd`, keeping `update` pure and testable.

## State machines

UI state is an enum whose variants are the states a screen can be in, each carrying only its own data: `Focus`, `MrPane`, `TicketPane`, `ItemView`, `Modal`, `Loadable`, `DetailState` in `app/state.rs`. New state goes in as a variant, so states that cannot happen cannot be written, rather than as booleans or `Option`s kept in step by hand.

- `State::focus()` is the map of screens. A new screen is a new variant there or in a pane enum; the compiler then points at `ui::keys::keys` (its keys, shown in the status bar and the `?` help) and `app::claude_task::current` (what `c` does).
- Keys can be moved with `[keys]` in the config (`app::keymap::Keymap`). A new action gets a name in `Action::NAMED`, and hints in `ui::keys::keys` name keys as they are pressed (`x`, `X`, `ctrl-x`, `⏎`, `esc`, joined with `/`), so the hint follows a moved key.
- Something opened (the ticket detail, a pane) starts from its constructor or `Default`, so nothing carries over from the last time it was open.
- Lists that change under the cursor (syncs, regrouping, loading more) keep the selection by identity, as `GitlabState::selection` and `reselect` do, never by row number alone.

## Logging

Logs go through `tracing`: the TUI writes to the file `kanso log` prints, commands that print a result (`kanso context`, `kanso config check`) write to stderr. Write them so a screen that stays empty or wrong can be traced back to its cause from the log alone.

Already logged centrally, so new code gets it for free by going through these:

- Every `Cmd` doing I/O runs through `Request::start(..)` (or `Request::write(..)` when it changes something in Jira or GitLab) and `finish(..)` in `app/cmd.rs`: what was asked and how long it took, failures as `warn`, writes as `info`.
- Each HTTP call is logged in the clients' `check` (`trace`, errors at `debug`); each failing `git` or `tmux` command at `debug`. Their callers log what the failure means.
- Every error notice shown to the user is logged by `update` (`error shown`), config saves by `ConfigDoc::save`, panics by the panic hook.

What new code logs itself:

- A fallback taken because something failed (a default prompt, terminal colors, Claude started without the threads) at `warn`; a fallback that is the normal case (no Omarchy, no cache yet) not at all, or at `debug`.
- A result `update` drops or ignores (it arrived for something no longer shown) at `debug`, with the id involved.
- Anything the user would otherwise wait on forever gets an answer instead: a missing client or a dropped result still ends in a `Failed` state or a removed `Loading` entry, and a log line.
- Something started or finished that the user will ask about later (Claude started or exited, a worktree made, a repo added) at `info`.
- `warn` is for what the user should know about and `debug` for the rest; a failure that repeats every sync is warned about once, then logged at `debug`. Pure data mapping (a missing optional API field becoming a default) and layout code log nothing.
- Never log tokens, passwords, request bodies or the prompt sent to Claude.

Check new logging with `kanso --debug` and `tail -f "$(kanso log)"`; `KANSO_LOG=kanso=trace` adds every HTTP call.

## Claude on every screen

`c` starts Claude for whatever is focused, `C` does the same with the prompt opened for editing. `app/claude_task.rs::current` maps each view, pane and panel row to a `claude::task::Task`; it is the single place that decides what Claude is asked.

Every feature that adds something to look at (a view, a pane, a panel section, a new kind of item) also defines what `c` does there:

1. Add its branch to `claude_task::current`, carrying the data Claude needs in the task's `Subject` and the `{name}` values its prompt uses in `vars`.
2. A new kind of work gets a `PromptKind`, a default prompt in `prompts/<name>.md` (opening with a `<!-- -->` comment that says when it is used and lists its variables), and its context in `claude/context.rs`.
3. Cover it in `c_starts_claude_for_whatever_is_focused` (`app/update.rs`), and list it in the README's Claude Code sessions table.
4. Keep `c/C claude` in that screen's hints in `ui::keys::keys`.

## Checks

Before committing: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. UI changes show up as insta snapshots under `src/ui/snapshots/`; review the diff, then accept with `INSTA_UPDATE=always cargo test`.

## Writing

- Comments explain what the code cannot say: a constraint, a workaround and its reason, an ordering requirement. Doc comments that restate a name or signature get deleted.
- Use a colon, comma or parentheses where a dash between clauses would go; the `—` character is never used, in code, docs or commits.
- User-facing text (notices, hints, README) is plain and short, in the style already there.
