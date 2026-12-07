# Slack in Kanso: plan

Send what Kanso shows (tickets, merge requests, review threads, failed jobs) to people and channels on Slack, and read and answer Slack in a view of its own. Built the way the rest of Kanso is: a `slack/` client, `domain` types, `Cmd`s for every call, a view with its own pane enum, and the action everywhere through the keymap and the palette (see `AGENTS.md`).

## 1. What it looks like

### Send to Slack (`f` / `F`, everywhere)

`f` ("forward") sends the item in view, resolved like `O`/`y` through `State::mr_in_view()` / `ticket_in_view()`, plus the selected thread or failed job in a merge request's panel. `F` does the same with the message opened for editing first, as `C` does for Claude's prompt. The palette gets both as "Send to Slack…" and "Send to Slack, edited…" on every ticket and merge request entry. `f` and `F` are free in every view today.

A modal opens:

```
╭ Send ORB-18513 to ──────────────────────────────────────────╮
│ > ma                                                        │
│                                                             │
│   Recent                                                    │
│ ▸ #otter-dev                       channel, 14 members      │
│   Marieke de Vries                 DM                       │
│   On this ticket                                            │
│   Marco Jansen                     assignee                 │
│   Channels and people                                       │
│   #maintenance                     channel                  │
│   Martijn Bakker                   DM                       │
│                                                             │
│ <ORB-18513> kestrel: fetch user per plan and add-on…   │
╰──────────── type to search · ↑/↓ pick · ⏎ send · esc cancel ╯
```

- Typing searches people (real and display name), public and private channels you are in, and group DMs.
- Before typing: recents first, then the people on the item (a merge request's author, reviewers and assignees; a ticket's assignee and reporter, and its merge request's people), matched to Slack users by email and then by name.
- With `f`, `⏎` on a recipient sends the one-liner at once. With `F`, `⏎` opens the message in the editor Kanso uses for prompts (`app/textarea.rs`), prefilled with the one-liner, to change or add to over several lines; `ctrl-s` sends, `esc` goes back to the recipients. Several recipients is a later addition, not the first cut.
- The preview at the bottom is the message as Slack will show it.
- After sending: a notice with "o opens it in Slack", and the share is remembered (below).

The one-liner, in Slack mrkdwn:

- Ticket: `<url|ORB-18513> kestrel: fetch user per plan and add-on subscription` (status, assignee)
- Merge request: `<url|kestrel!812> Fetch users per subscription` (draft, pipeline passed, 1 approval left)
- Thread: `<permalink|Thread on kestrel!812> by Marco: "Should this be cached?"`
- Failed job: `<job url|phpunit failed> on kestrel!812`

Slack unfurls the links itself where the workspace has the Jira and GitLab apps, so the line stays short.

### Where it was shared

Every send is recorded (item, conversation, permalink, time). The ticket detail and the merge request panel get a small "Shared on Slack" line ("#otter-dev, 2h ago"), `o` on it opens the message. Later (S3) the same section also lists where others mention the item, through `search.messages`.

### The Slack view (Alt+5, Settings moves to Alt+6)

```
╭ Slack ───────────────╮ ╭ #otter-dev ──────────────────────────────────────────╮
│ Direct messages      │ │ Marieke  09:12                                       │
│ ▸ Marieke de Vries 2 │ │   Can someone look at ORB-18513? kestrel!812 fails   │
│   Marco Jansen       │ │   ↳ 3 replies, last 09:40                            │
│ Channels             │ │ Marco  09:45                                         │
│   #otter-dev       5 │ │   Merged, thanks                                     │
│   #maintenance       │ │                                                      │
│ Shared from Kanso    │ │                                                      │
│   ORB-18513 → #otter │ │ > write a message                                    │
╰──────────────────────╯ ╰──────────────────────────────────────────────────────╯
```

- Left: direct messages, then channels, newest activity first, with what is new since you last read them; `/` filters.
- Right: the conversation, threads folded to a reply count; `⏎` opens a thread, `r` replies in it, typing at the bottom posts to the conversation.
- Messages read like a merge request's description and threads do, through the same code (`ui::thread::markdown_body`, `draw_images`, see "Rendering Markdown" in `AGENTS.md`): Markdown with code blocks and headings, images inline, `j`/`k` scrolling, links Ctrl-clickable, text selectable with the mouse (Kanso captures the mouse only while Claude is focused). Slack's mrkdwn is turned into Markdown first (`domain/slack.rs::to_markdown`: `*bold*`, `_italic_`, `~strike~`, `<url|text>`, `<@U…>` to the person's name, `<#C…|name>` to `#name`, `:emoji:` to the character); images are Slack files fetched with the credentials into the same image map as GitLab's and Jira's.
- Ticket keys and merge request references in messages are links: `⏎` on a message that names one opens it in Kanso (the ticket detail, the merge request panel), `\` and `O` work as everywhere.
- `o` opens the conversation or message in the Slack app (`slack://` deep link, else the browser).
- `c` starts Claude about the thread: about its ticket or merge request when it names one (with the thread added to the context), otherwise a chat with the thread as context. A new `PromptKind::SlackThread` with `prompts/slack.md`.

## 2. Access

Installing a Slack app in the workspace is ruled out. That closes Slack's official route: every token of the public Web API (bot `xoxb-`, user `xoxp-`) comes from an installed app. What remains:

**A. The session of your own Slack login. Chosen.** The Slack web and desktop clients call the same Web API with a session token (`xoxc-…`) and the `d` cookie of the signed-in browser. Kanso would make those calls with that pair, as you, with everything this plan describes: sending, reading, replying, images. Open-source clients and exporters (slackdump among them) work this way.

- Setup: `kanso slack login` asks for both, copied once from the browser's developer tools while signed in to Slack (the `token` form value of any request to slack.com/api, and the `d` cookie), checks them with `auth.test`, and keeps them in the system keyring like the other tokens (`slack-token`, `slack-cookie`); `cmd:` and `env:` work as well.
- They last as long as that browser session: signing out of Slack there, or Slack ending the session, makes every call answer `invalid_auth`. Kanso then says "Slack signed you out: kanso slack login" once, in the view and in `kanso doctor`, rather than failing on every poll.
- What to weigh: this is not a route Slack documents for third parties, and a workspace that does not allow apps may not allow this either. The pair is a full session secret (anyone holding it is you on Slack), so it never leaves the keyring, is never logged, and is sent only to slack.com.

**B. No credentials at all.** Kanso does not talk to Slack. `f` copies the one-liner (as rich text, like `y` does for a merge request's link) and, when a Slack link to the person or channel was saved for it, opens that conversation in the Slack app (`slack://channel?team=…&id=…`) to paste into. No reading, no Slack view, no recipient search beyond names you saved. Slack's deep links cannot prefill a message.

Kanso uses A. B stays the fallback should the session route have to go: only the copy part of S1 would remain.

## 3. How it is built

| Piece | Where | What |
|---|---|---|
| Client | `slack/client.rs` | Web API over `reqwest`, the session token in the request and the `d` cookie as a cookie. Slack answers 200 with `{"ok": false, "error": …}`, so `check` reads `ok`; 429 carries `Retry-After`; lists page with `response_metadata.next_cursor` (one helper, like `offset_pages`). Logged in `check` like the other clients, never the token or message text. |
| Wire types | `slack/dto.rs` | `users.list`, `users.conversations`, `conversations.history`/`replies`/`info`/`open`, `chat.postMessage`, `chat.getPermalink`, `auth.test`. |
| Domain | `domain/slack.rs` | `SlackUser`, `Conversation { id, kind, name, last_read, latest }`, `Message { ts, user, text, thread_ts, replies }`, `Share`. Pure and tested: `message_for(item, note)` (mrkdwn, escaping `&`, `<`, `>`), `people_for(item, users)` (email, then name), `refs_in(text)` (ticket keys and `project!iid` in a message). |
| Cache | `store/` | Users and conversations in two tables, refreshed at start and daily (a large workspace's `users.list` is many pages). `kv` for recents and the share log. |
| Send | `app/share.rs`, `ui/share.rs` | `Modal::Share { item, edit, stage }` with `stage` a state machine: `Pick { query, cursor }` → (with `F`) `Edit { to, editor }` → `Sending` → done or `Failed`. `Action::Share` and `Action::ShareEdit` in `Action::NAMED` (so `[keys]` can move them), bound in each view's keymap block and `common`, handled once near the top of `act`; hints in `ui::keys::keys` next to `O`/`y`. Palette: `Do::Share` in the shared block of `actions`, so every entry with a ticket or merge request gets it. `Cmd::SlackSend` through `Request::write` ("send ORB-18513 to #otter-dev"). |
| View | `app/slack_view.rs`, `ui/slack.rs` | `View::Slack` in `View::ALL` before `Settings`, `Focus::Slack(SlackPane)` with `SlackPane::{List, Conversation, Thread, Compose}`, its own `ListFilter`, selection kept by conversation id and message `ts` across polls. |
| Claude | `app/claude_task.rs`, `claude/context.rs`, `prompts/slack.md` | The `Focus::Slack` branches of `current`; the thread as context; covered in `c_starts_claude_for_whatever_is_focused`; a row in the README's sessions table. |
| Live | `sync/` | A Slack poll loop: the open conversation every 5 s, DMs and recent channels every 30 to 60 s, the rest on demand; well inside Tier 3 (about 50 calls a minute). Socket Mode only if polling proves too slow. |
| Notices | `domain/notify.rs` | `EventKind::SlackDm` and `SlackMention` (S3), each on and off in Settings like the others. |
| Demo | `demo.rs` | Made-up people, channels and messages; sends answered with success. |

## 4. Milestones

**S1: send.** Done. What was asked for, on its own useful. As built: the directory is one cached value in the store's `kv` (not two tables), refreshed on start when older than a day; the "Shared on Slack" line is a `Slack` row with the permalink as a Ctrl-clickable link rather than a selectable row; sending a thread or failed job sends its merge request.
`kanso slack login`, config, Settings section, wizard step, doctor check; client calls `auth.test`, `users.list`, `users.conversations`, `conversations.open`, `chat.postMessage`, `chat.getPermalink`; the cache; the Send modal from `f`/`F` and the palette with recents and the item's people; the share log and "Shared on Slack" in the ticket detail and merge request panel. Tests: the client against `wiremock`, the modal through `update`, `message_for` and `people_for` as unit tests, snapshots of the modal and the preview.

**S2: the view.** Done. Read and answer.
Conversation list with what is new, history and threads, posting and replying, references opening in Kanso, `o`, `c`, `/`. As built: what is new comes from `client.counts`, the call the Slack web client makes for its sidebar (undocumented, so every field is optional; conversations it names that the cached directory lacks are looked up with `conversations.info`, a few per poll). `m` opens the message box and `r` replies in the selected message's thread, rather than typing at the bottom straight away, so `j`/`k` and the other keys keep working while reading. `⏎` on a message opens its thread; what it names opens with `\` and `O` as everywhere. Polling is a 5 second `SlackEvent::Tick` from `app::run` while Slack is set up: it does nothing unless the view is shown, then fetches the open conversation or thread, and the counts every sixth tick. Opening a conversation marks it read (`conversations.mark`). The list has no "Shared from Kanso" section; that stays in the ticket detail and merge request panel. Tests: the flow through `update` (open, read, mark, reply, post), `c` in `c_starts_claude_for_whatever_is_focused`, the client calls against `wiremock`, `to_markdown` and `references` as unit tests, snapshots of a conversation and the message box.

**After S2: groups.** Done. Sections of the user's own above Direct messages, Group messages and Channels (group messages have their own section, named by the others in them, so a search for a person finds the direct message with them first) (`a` to put a conversation in one, `x` to take it out or remove the group, `Enter` on any title folds it, as the board's lanes do). Groups are user data, so they live in the config as `[[slack.groups]]`, written with `ConfigDoc::set_slack_groups` and naming conversations readably (`#channel`, `@handle`, else the id; `Directory::find` reads them back). Which sections are folded is view state, kept in the store like the board's lane folds. The list's cursor is a `SlackKey` (a section or a conversation) so it stays put while the list reorders.

**After S2: unread.** Done. An Unread section on top gathers every conversation with news, out of its own section until read. `u` marks unread as Slack's "Mark unread" does: `conversations.mark` to just before the selected message (`ts_before`), or its latest from the list; the view goes back to the list, since the poll would otherwise read it again. In a thread `u` calls `subscriptions.thread.mark` with `read=0`, which the Slack web client uses and the public API does not document; a failure shows as an error. Kanso does not track thread read state itself, nor mark threads read when opening them.

**After S2: day and New lines.** Done. A rule with the day (Today, Yesterday, or `Saturday, December 5th`, with the year when it is not this one) above each day's first message, and one ending in New above the first message after `last_read` as it was on opening; opening marks the conversation read at once, so the conversation's `Reading` keeps that `last_read` (and a thread opened from it carries it back). Both on one line when they fall on the same message. Messages then show only their time. Threads get no New line, as Kanso does not track their read state.

**After S2: message menu, edit, delete, palette.** Done. `Enter` on a message opens a menu (`Modal::SlackMenu`) listing what its keys do; picking one runs the same `Action` through `update::act`, so the menu and the keys cannot drift apart, and a moved key shows as moved. `e` puts my message in the message box (`Writing::edits` holds its `ts`) and `chat.update`s it; `d` asks (`Modal::SlackDelete`), then `chat.delete`. Text goes through `domain::slack::editable` on the way into the box (`<@U1>` as `@handle`, `<#C1>` as `#name`) and `sendable` on the way out, for new messages too. The selected message gets a box; the conversation's `Reading::scroll` is what the render last scrolled to (back through `Msg::Drawn`), so moving the cursor scrolls only once the box would leave the view. Ctrl+K lists channels and direct messages (`palette::Target::Slack`), not group messages.

**After S2: the message box.** Always under a conversation or thread; `Reading::writing` holds its draft and `Reading::keys` (`KeysIn::Messages` or `Box`) where the keys go, so leaving the box keeps the draft. `j` past the newest message enters it, `Esc` or `↑` on its first line leaves it (dropping an edit, keeping a draft). After a new message is sent the keys stay in the box; after an edit they go back to the message.

**After S2: recent.** Done. A Recent section under Unread holds the five read conversations with the latest activity (`latest` from the counts), moved out of their own sections as Unread does, so each conversation is listed once and the selection stays by id. They are picked before the `/` filter applies, so a search does not pull matches into Recent.

**S3: aware.** Slack comes to you.
Notifications for DMs and mentions, Dashboard entries for "asked on Slack" (a DM or mention naming one of your tickets or merge requests), "Discussed on Slack" via `search.messages` in the ticket detail and merge request panel.

## 5. Decisions

1. No Slack app can be installed in the workspace. Kanso uses the session of your own Slack login (section 2, A).
2. Messages are posted as you, never as a bot.
3. Both: sending from everywhere, and a full read-and-reply Slack view that reads like the merge request and ticket views (scrolling, selecting text, images, Markdown).
4. Slack is Alt+5, Settings moves to Alt+6.
5. `f` sends the one-liner; `F` opens it in the editor first.

## 6. Risks

- **The session ends.** Signing out of Slack in that browser, or Slack ending the session, stops Kanso's Slack until `kanso slack login` is run again.
- **Unread counts.** The public API gives `last_read` per conversation, not Slack's own unread badges; "new since you last read" is computed from it, and may differ slightly from the Slack app.
- **Acting as you.** The session can post anywhere you can. Sending only ever happens on `⏎` in the modal, and every send is logged (what and where, not the text).
- **Big workspaces.** `users.list` pages through everyone; cached and refreshed in the background, never on the key press.
- **Escaping.** Ticket titles with `<`, `>` or `&` break mrkdwn links unless escaped; `message_for` is tested on them.
