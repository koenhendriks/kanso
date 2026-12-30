# Kanso

Terminal cockpit for Jira, GitLab merge requests and Claude Code. `docs/PLAN.md` holds the architecture and milestones.

## Architecture

Elm-style: keys, mouse and async results arrive as `Msg`, `app::update` changes `State` and returns `Cmd`s, the `Executor` (`app/cmd.rs`) runs them on tokio and answers with new `Msg`s. `ui::view` renders `&State` and returns a small `Drawn` the loop sends back as `Msg::Drawn` (for things only the render knows). Network, disk and process work belongs in a `Cmd`, keeping `update` pure and testable.

## Map of the code

Start here to find where a change goes. User-facing behavior is documented in `README.md`; this file is how it is built.

- `app/` is the core. `state.rs` holds all UI state, the `Focus` map and helpers like `mr_in_view`, `ticket_in_view`, `list_filter`. `update.rs` is the pure `update`/`act` that turn keys and mouse into state changes and `Cmd`s. `cmd.rs` is the `Cmd` enum and the `Executor` (all I/O). `msg.rs` is the `Msg` enum. `keymap.rs` maps keys to `Action`s per view and allows remapping.
- Per-screen logic in `app/`: `dashboard.rs`, `claude_view.rs`, `menu.rs` (the board card menu), `palette.rs` (`Ctrl+K`), `create.rs` (new tickets), `review.rs` (approve / request changes), `chat.rs`, `ignore.rs`, `settings.rs`, `thread.rs`, `share.rs` (`f`/`F`, the Send to Slack modal), `slack_view.rs` (the Slack view: list, conversation, thread, message box, polling on `SlackEvent::Tick`), `sentry_view.rs` (the Sentry view: the issue list, the selected issue's latest event fetched one at a time, refresh on `SentryEvent::Tick`, `x` to resolve, archive or reopen (`StatusChange`, shown at once and undone when refused), and `task` for `c`; links to tickets and merge requests are mentions, found by `State::sentry_tickets`/`sentry_mrs`, and the other way by `sentry_of_ticket`/`sentry_of_mr`, which the ticket and merge request details list and `E` opens), `mail_view.rs` (the Mail view: conversations grouped from the inbox's messages, `selected` as `None` for the inbox row on top, which `c` and `⏎` start Claude on as a whole, the thread beside, `x`/`u`/`!` as optimistic `MailChange`s undone when refused, `task` for `c`), `outlook_view.rs` (the Calendar view, `View::Outlook` in code and `[outlook]` in the config: the week as a grid, drawn by `ui/outlook_grid.rs`, or as an agenda, and a meeting's detail, `H`/`L` week navigation, weeks kept by their Monday and the current one cached, refetch on `OutlookEvent::Tick`, `x` answering an invitation through `Modal::Rsvp`, shown at once and put back when refused), `colleague.rs` (`p` in the Calendar: the picker over the directory and a colleague's calendar shown in place of mine until `leave`; `find`, `my_copy` and `invitation` tell their events from mine, so only mine are answered; `OutlookOn::week`/`shown` are the week on screen, `week_start`/`weeks` always mine), `summary.rs` (the Dashboard's daily summary: `snapshot` is the Markdown Claude is shown, `tick` writes it once a day when due, `regenerate` on `S`, `Tab` hands it the keys (`DashboardPane::Summary`: a focus item as a whole, which `task` starts Claude on with everything it is about, or one of its references; `picks_in` resolves those to a `Pick`: tickets and known merge requests, or an inbox conversation for a mail sender (`mail_of`), which `key` opens in the Mail view and `c` asks about through `mail_view::task_of`; `dashboard::selected` returns a picked ticket or merge request, so every Dashboard action and `mr_in_view`/`ticket_in_view` act on it); `Cmd::GenerateSummary` fetches the unread Slack messages and the text of the inbox mail `mail_asks` lists, then `claude/summary.rs` runs `claude -p` with `domain::summary::SCHEMA` as `--json-schema` and no tools, MCP servers or settings; `ui/summary.rs` draws it), `notifications_view.rs` (the Notifications view: every `Sent` notification, kept in the store's `sent_notifications` and arriving as `Msg::Sent` from `Cmd::Notify`; a `Notification` carries what it `Opens`, which `open` goes to on `⏎` and on a click on the desktop (`Msg::OpenNotification`, sent from the thread that waits for the click), and `mr_in_view`/`ticket_in_view` make the shared keys act on it; `read_in_view` marks those about what is in view read after every key, click and arrival, with `InView` saying what each view shows, so a new kind of `Opens` gets a variant there; drawn by `ui/notifications.rs`), `history.rs` (back and forward: a `Place` derived from the state after every key or click, so handlers record nothing; a new kind of opened item gets a variant there, how `Place::of` sees it and how `show` reopens it), plus `launch.rs` (starting Claude) and `claude_task.rs` (what `c` asks).
- `ui/` has `view` and one renderer per screen, `keys.rs` (status-bar hints and the `?` help), `theme.rs`, `images.rs`, `links.rs` (OSC 8 hyperlinks), `glyphs.rs` (ASCII mode). Markdown bodies with inline images (merge request and ticket descriptions, review threads, comments, Slack messages) all go through `thread::markdown_body`/`draw_images` (see Rendering Markdown below), so that fix lands once.
- `domain/` is pure types and logic, no I/O: `issue`, `mr` (`MergeRequest`, `MrRole`), `board`, `filter` (`TextFilter`), `link`, `markdown`, `session`, `notify`, `ignored`, `slack` (recipients, matching an item's people, the mrkdwn one-liner).
- `slack/` is the Slack client over the session of the user's own browser login (`xoxc-` token in the form body, `d` cookie as a cookie; no Slack app): `client.rs` (the `ok: false` envelope, cursor paging), `dto.rs`, `mod.rs` (`directory`, `send`). Plan and milestones in `docs/SLACK.md`.
- `sentry/` runs the `sentry` CLI (`issue list --json`, `issue view --json`) with the user's own sign-in; Kanso holds no Sentry token. `domain/sentry.rs` holds `SentryIssue`, `SentryDetail` and how an issue is mentioned (`mentioned_in`, and `references` kept on a merge request instead of its description). Never log or keep the event's request headers, cookies or body.
- `outlook/` reads the Microsoft 365 calendar over Exchange Web Services with the mail sign-in (`ews.rs`: SOAP through `roxmltree`, a week as FindItem then GetItem with attendees and my answer, and answering with AcceptItem/TentativelyAcceptItem/DeclineItem; EWS ends in Exchange Online in April 2027), falling back to a published iCalendar feed (no OAuth or admin consent, read-only; the feed URL is a secret in the keyring): `ics.rs` (pure parsing and recurrence expansion bounded to the shown week, on a day-number so it leans on no calendar-crate API, DST via `jiff` only at the end), `mod.rs` (`OutlookClient`: Exchange first, the feed when it fails; `fetch_events`, `respond`, the `client` factory), `cli.rs` (`kanso outlook events`/`respond`, JSON for Claude). `domain/outlook.rs` holds `CalendarEvent`, its `Meeting` (organizer, attendees, `Response`, the Exchange `ItemRef`) and `Rsvp`. Why a feed and not Graph, and what it does and does not carry, is in `docs/OUTLOOK.md`.
- `ui/mail_body.rs` draws a mail's HTML (links as their text, pictures through `thread::draw_images`, fetched by `Cmd::FetchMailImage` into `MailOn::images`). `mail/` reads Outlook mail over IMAP (`async-imap` over `tokio-rustls`) with XOAUTH2: `auth.rs` (the Microsoft device code sign-in with Thunderbird's public client id, so no app registration or admin consent, and the refresh token, rotated and written back to the keyring entry `mail-refresh`), `parse.rs` (`mail-parser`: headers to `MailMessage`, a body to text), `mod.rs` (`MailClient`: list and search by `Query`, a message, a thread from the folder and Sent, flags, move and archive), `cli.rs` (`kanso mail ...`, JSON for Claude and scripts), `workspace.rs` (the folder `c` starts Claude in: a `CLAUDE.md` from `skills/kanso-mail/SKILL.md` and settings that allow the read commands). `domain/mail.rs` holds the types, conversation grouping (`group`, a union-find over Message-ID, In-Reply-To, References and Outlook's Thread-Index) and `strip_quoted`. Never log tokens or mail bodies. Plan in `docs/MAIL.md`.
- `jira/` and `gitlab/` are the API clients: `client.rs` (HTTP), `dto.rs` (wire types), `mod.rs` (map to `domain`, and the read/write calls).
- `claude/` launches and tracks sessions: `launch.rs`, `tmux.rs` (the `tmux -L kanso` server), `task.rs`/`prompt.rs`/`context.rs` (what Claude is told), `transcript.rs` (working or waiting), `processes.rs` (sessions Kanso did not start), `index.rs` (every transcript on this PC read into `domain::local_session` for the Claude view's `/` search, cached by mtime and size, and the short ids of background jobs; `claude_view::refind` ranks them when the query changes, not in `rows`, and `open_found` attaches or resumes with `claude --bg --resume` first).
- `term/` is the terminal and the embedded Claude: `tui.rs` (raw mode, alt screen, mouse and kitty keys), `input.rs` (crossterm events to `Msg`), `keys.rs` (crossterm key and mouse to the bytes a pty expects), `embed.rs` (the pty and its `vt100` screen).
- Top level: `autostart.rs` (`[ui] start_at_login`: the XDG autostart entry running `kanso --login`, which `main.rs` turns into `singleton::start_hidden` or a terminal; written at every start and on a settings save), `tray.rs` (the tray icon, a StatusNotifierItem over `ksni`, only for the Kanso in its own session: show, restart through `Msg::Restart` and `singleton::restart`, quit), `sound.rs` (notification sounds: Kanso's own built in from `notifications/`, the user's in `sounds/` beside the config, played by the first of `pw-play`, `paplay`, `mpv`, `ffplay`), `singleton.rs` (the one-instance `tmux -L kanso-ui`), `config/`, `store/` (SQLite cache), `sync/` (poll loops), `setup/` (first-run wizard), `doctor.rs`, `demo.rs`, `cli.rs`, `paths.rs`.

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

`c` starts Claude for whatever is focused, `C` does the same with the prompt opened for editing. `Ctrl-c` and `Ctrl-Shift-c` do the same without opening the Claude view: `Task::stay` carries that through the modals, and the launch then answers with `Msg::LaunchStaying` (`launch::staying_event`), which only sets notices. `app/claude_task.rs::current` maps each view, pane and panel row to a `claude::task::Task`; it is the single place that decides what Claude is asked.

Every feature that adds something to look at (a view, a pane, a panel section, a new kind of item) also defines what `c` does there:

1. Add its branch to `claude_task::current`, carrying the data Claude needs in the task's `Subject` and the `{name}` values its prompt uses in `vars`.
2. A new kind of work gets a `PromptKind`, a default prompt in `prompts/<name>.md` (opening with a `<!-- -->` comment that says when it is used and lists its variables), and its context in `claude/context.rs`.
3. Cover it in `c_starts_claude_for_whatever_is_focused` (`app/update.rs`), and list it in the README's Claude Code sessions table.
4. Keep `c/C claude` in that screen's hints in `ui::keys::keys`.

## Actions that work everywhere, and the palette

Many merge request and ticket actions (`O`, `y`, `Y`, `A`, `R`, `v`) act on whatever is in view, not one screen. They resolve the target through `State::mr_in_view()` or `ticket_in_view()`, which pick it per `Focus` in `state.rs`. To add one: bind the key in `keymap.rs` for each view's block (and `common`, which covers the board and the ticket detail), handle it once near the top of `act` before the per-view dispatch, and add the hint in `ui::keys::keys` wherever the related action already shows.

The palette (`app/palette.rs`) is the other place every action must appear. `candidates` builds an `Entry` for everything; `actions(state, target)` lists what one target can do, and a shared block there adds the related ticket's and merge request's actions to every entry, so a new kind of entry gets them without new code. `run` dispatches a chosen `Do`, usually by calling the same `update::` helper the key uses. `results` lists what is in view first (`Kind::InView`, built by `in_view`). Action keys must stay unique per target: a test checks.

## Rendering Markdown

Every Markdown body Kanso shows (merge request and ticket descriptions, review threads, ticket comments, Slack messages) is rendered the same way, so an improvement is made once. `ui::thread::markdown_parts` turns Markdown into lines and image references; `ui::thread::markdown_body` wraps a body into a box (at a given indent), drops a caption row per image, and keeps blank rows under it; `rows_above` then `draw_images` paint the pictures over those rows after the `Paragraph` is drawn. Links are drawn as their label alone, the address kept beside it as a `Placed::Link` that `draw_images` makes a terminal link, and quotes get a bar on every row; so a caller that draws a body without images still calls `rows_above`/`draw_images` for its links. A caller that needs selectable images (the merge request panel, Slack messages) passes an `on_image` closure; others pass `|_, _| false`. `render_full_image` draws one over the whole view for both. Images are fetched into a map keyed by URL: GitLab's into `GitlabState::images` (`Cmd::FetchImage`), Jira's into `State::ticket_images` (`Cmd::FetchTicketImage`), Slack's into `SlackOn::images` (`Cmd::FetchSlackImage`, with the session, only to slack.com). Jira descriptions and comments reference attachments by file name; `jira::adf::to_markdown_with` resolves those to `![alt](url)` against the issue's `image_attachments`, so the shared renderer and fetch see a normal Markdown image. Links are separate and already global: `ui::links::apply` runs over the whole frame buffer each draw, so any URL anywhere is an OSC 8 hyperlink without per-view code.

## Filtering

`/` filters the list in view. `ListFilter` (in `state.rs`) is held per view: the board, the dashboard, `gitlab`, `claude_view` and the settings each have their own, and `State::list_filter`/`list_filter_mut` pick the one the current view shows. The board filter is fuzzy (`TextFilter::new`); every other list matches whole words (`TextFilter::words`), since fuzzy over long rows matches too much. Each list builder applies its own filter; opening an item the filter hides clears the filter.

## The embedded Claude terminal

A Claude session runs in its own `tmux -L kanso` session; `term/embed.rs` drives it over a pty and keeps its screen with `vt100`. While the shown session has the keys, `claude_view::key` and the mouse handler turn crossterm events into the bytes a real terminal would send (`term/keys.rs`: `bytes` for keys, `mouse_sgr` for the wheel and clicks) and write them to the pty as `Cmd::TermInput`. Mouse reporting is on only while a Claude session is focused: the main loop toggles it with `tui::set_mouse` and `singleton::set_mouse` (tmux `set -g mouse`) on `Focus::Claude`, so selecting text and Ctrl-clicking OSC 8 links keep working in every other view. Inside a session Kanso opens links itself: a Ctrl-click becomes `Cmd::OpenTermLink`, which reads that row back from tmux (`tmux::capture_row`), since `vt100` drops the hyperlinks Claude writes, and `ui::links::at` finds the address.

Modified keys (Shift+Enter, Shift+Tab) and the mouse need the kitty keyboard protocol and mouse reporting. `term/tui.rs` turns both on for Kanso's own terminal; the `tmux -L kanso-ui` config in `singleton.rs` forwards them (`extended-keys always`, `extended-keys-format csi-u`, `mouse on`), because crossterm parses only the `csi-u` form, not tmux's default `CSI 27 ~`. The embedded `tmux -L kanso` passes the forwarded bytes straight through to Claude, so it needs nothing extra. That config is read only when the server starts, so a change to it is not live until Kanso is fully quit (see Running).

The Claude pane's rect and the merge request panel's scroll measurements are things only the render knows: `ui::view` returns them in `Drawn`, the loop sends `Msg::Drawn`, and `update` stores them (to place mouse events in Claude's grid, and to scroll a long description).

## GitLab and Jira

Reads and writes live in `gitlab/mod.rs` and `jira/mod.rs`, over `gitlab/client.rs` (GraphQL and REST) and `jira/client.rs`; `dto.rs` holds the wire types and `map`/`from_*` turn them into `domain` types. A write is a `Cmd` that calls one of these and answers with a `Msg`; it goes through `Request::write` for logging. GitLab sets assignees and reviewers as a whole list by numeric id (`set_people`), so to add yourself you send the current ids plus yours, never a bare `[me]`.

A ticket's development-panel merge requests come from Jira's `dev-status` endpoints (`jira::fetch_mr_links`), queried per board issue. A board spans several Jira projects, and a project that denies the "View Development Tools" permission answers those endpoints with 403 for all its issues. Such an issue is skipped, not treated as a failure, so one forbidden project does not drop the whole board's links; other errors still propagate so the sync can retry. The panel's integration sources are discovered from the first issue that answers, then reused.

## Running and trying changes

- `cargo run -- demo` opens the UI on made-up data, without Jira or GitLab: the quickest way to try keys, and what the README screenshots and the insta snapshots come from.
- `cargo run -- --here` runs in the current terminal instead of taking over the `tmux -L kanso-ui` singleton, which is easier to start and stop while developing.
- After changing the singleton's tmux config, quit a running Kanso fully with `q` (not `Ctrl-z`, which keeps the old server) before testing, or the new config is not read.
- To update the binary the user runs: `cargo install --path . --locked --root ~/.local`.
- Releases come from a `vX.Y.Z` tag: `.github/workflows/release.yml` builds the binary, publishes the GitHub release and pushes `kanso-tui-bin` and `kanso-tui-git` (`packaging/aur`) to the AUR. Steps in the README's Releasing section.

## Checks

Before committing: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. UI changes show up as insta snapshots under `src/ui/snapshots/`; review the diff, then accept with `INSTA_UPDATE=always cargo test`.

## Writing

- Comments explain what the code cannot say: a constraint, a workaround and its reason, an ordering requirement. Doc comments that restate a name or signature get deleted.
- Use a colon, comma or parentheses where a dash between clauses would go; the `—` character is never used, in code, docs or commits.
- User-facing text (notices, hints, README) is plain and short, in the style already there.
- The repository is public. Test data, examples, docs and commit messages use made-up companies, people, projects and ticket keys (`acme`, `storefront`, `KAN`, `SHOP`), never real ones from a workplace.
