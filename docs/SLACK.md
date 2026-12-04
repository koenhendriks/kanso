# Slack in Kanso: plan

Send what Kanso shows (tickets, merge requests, review threads, failed jobs) to people and channels on Slack, and read and answer Slack in a view of its own. Built the way the rest of Kanso is: a `slack/` client, `domain` types, `Cmd`s for every call, a view with its own pane enum, and the action everywhere through the keymap and the palette (see `AGENTS.md`).

## 1. What it looks like

### Send to Slack (`>`, everywhere)

`>` sends the item in view, resolved like `O`/`y` through `State::mr_in_view()` / `ticket_in_view()`, plus the selected thread or failed job in a merge request's panel. The palette gets the same as "Send to Slack…" on every ticket and merge request entry. `>` is free in every view today and reads as "forward".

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
│ Note  (optional, ⏎ adds one, ctrl-⏎ sends without)          │
│                                                             │
│ <ORB-18513> kestrel: fetch user per plan and add-on…   │
╰──────────── type to search · ↑/↓ pick · ⏎ next · esc cancel ╯
```

- Typing searches people (real and display name), public and private channels you are in, and group DMs.
- Before typing: recents first, then the people on the item (a merge request's author, reviewers and assignees; a ticket's assignee and reporter, and its merge request's people), matched to Slack users by email and then by name.
- `⏎` on a recipient moves to an optional note, `⏎` again sends. Several recipients is a later addition, not the first cut.
- The preview at the bottom is the message as Slack will show it.
- After sending: a notice with "o opens it in Slack", and the share is remembered (below).

The message, in Slack mrkdwn, one line plus the note:

- Ticket: `<url|ORB-18513> kestrel: fetch user per plan and add-on subscription` (status, assignee)
- Merge request: `<url|kestrel!812> Fetch users per subscription` (draft, pipeline passed, 1 approval left)
- Thread: `<permalink|Thread on kestrel!812> by Marco: "Should this be cached?"`
- Failed job: `<job url|phpunit failed> on kestrel!812`

Slack unfurls the links itself where the workspace has the Jira and GitLab apps, so the line stays short.

### Where it was shared

Every send is recorded (item, conversation, permalink, time). The ticket detail and the merge request panel get a small "Shared on Slack" line ("#otter-dev, 2h ago"), `o` on it opens the message. Later (S3) the same section also lists where others mention the item, through `search.messages`.

### The Slack view (Alt+5)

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
- Ticket keys and merge request references in messages are links: `⏎` on a message that names one opens it in Kanso (the ticket detail, the merge request panel), `\` and `O` work as everywhere.
- `o` opens the conversation or message in the Slack app (`slack://` deep link, else the browser).
- `c` starts Claude about the thread: about its ticket or merge request when it names one (with the thread added to the context), otherwise a chat with the thread as context. A new `PromptKind::SlackThread` with `prompts/slack.md`.

## 2. Access

- **An internal Slack app, created from a manifest.** `kanso slack manifest` prints it; the user creates the app at api.slack.com/apps "from a manifest", installs it to the workspace and pastes the User OAuth Token (`xoxp-…`) into Kanso. No OAuth flow, no redirect URL, no server. An internal (customer-built) app keeps Slack's normal rate limits; the much lower 2025 limits on `conversations.history` apply to commercially distributed apps outside the Marketplace.
- **A user token only, no bot.** Messages go out as you, to anyone and any channel you can reach, without inviting a bot anywhere. Kanso sends only on an explicit `⏎`.
- **Scopes (user):** `chat:write`, `users:read`, `users:read.email` (to match Jira and GitLab people by email), `channels:read`, `groups:read`, `im:read`, `mpim:read`, `im:write` and `mpim:write` (to open a DM), and for the view `channels:history`, `groups:history`, `im:history`, `mpim:history`. S3 adds `search:read`. To check against the method pages before the manifest is written: `conversations.open`'s exact scopes.
- **Config:** `[slack] token` as a `SecretSource` like Jira's and GitLab's (keyring entry `slack-token`), plus `team_channels` (shown first when sending) and the poll interval. A Slack section in Settings, an optional step in the setup wizard, and `kanso doctor` checks the token (`auth.test`) and the granted scopes (the `x-oauth-scopes` response header) against what Kanso needs, naming the missing ones.

## 3. How it is built

| Piece | Where | What |
|---|---|---|
| Client | `slack/client.rs` | Web API over `reqwest` with a Bearer token. Slack answers 200 with `{"ok": false, "error": …}`, so `check` reads `ok`; 429 carries `Retry-After`; lists page with `response_metadata.next_cursor` (one helper, like `offset_pages`). Logged in `check` like the other clients, never the token or message text. |
| Wire types | `slack/dto.rs` | `users.list`, `users.conversations`, `conversations.history`/`replies`/`info`/`open`, `chat.postMessage`, `chat.getPermalink`, `auth.test`. |
| Domain | `domain/slack.rs` | `SlackUser`, `Conversation { id, kind, name, last_read, latest }`, `Message { ts, user, text, thread_ts, replies }`, `Share`. Pure and tested: `message_for(item, note)` (mrkdwn, escaping `&`, `<`, `>`), `people_for(item, users)` (email, then name), `refs_in(text)` (ticket keys and `project!iid` in a message). |
| Cache | `store/` | Users and conversations in two tables, refreshed at start and daily (a large workspace's `users.list` is many pages). `kv` for recents and the share log. |
| Send | `app/share.rs`, `ui/share.rs` | `Modal::Share { item, stage }` with `stage` a state machine: `Pick { query, cursor }` → `Note { to, text }` → `Sending` → done or `Failed`. `Action::Share` in `Action::NAMED` (so `[keys]` can move it), bound in each view's keymap block and `common`, handled once near the top of `act`; hints in `ui::keys::keys` next to `O`/`y`. Palette: `Do::Share` in the shared block of `actions`, so every entry with a ticket or merge request gets it. `Cmd::SlackSend` through `Request::write` ("send ORB-18513 to #otter-dev"). |
| View | `app/slack_view.rs`, `ui/slack.rs` | `View::Slack` in `View::ALL`, `Focus::Slack(SlackPane)` with `SlackPane::{List, Conversation, Thread, Compose}`, its own `ListFilter`, selection kept by conversation id and message `ts` across polls. |
| Claude | `app/claude_task.rs`, `claude/context.rs`, `prompts/slack.md` | The `Focus::Slack` branches of `current`; the thread as context; covered in `c_starts_claude_for_whatever_is_focused`; a row in the README's sessions table. |
| Live | `sync/` | A Slack poll loop: the open conversation every 5 s, DMs and recent channels every 30 to 60 s, the rest on demand; well inside Tier 3 (about 50 calls a minute). Socket Mode only if polling proves too slow. |
| Notices | `domain/notify.rs` | `EventKind::SlackDm` and `SlackMention` (S3), each on and off in Settings like the others. |
| Demo | `demo.rs` | Made-up people, channels and messages; sends answered with success. |

## 4. Milestones

**S1: send.** What was asked for, on its own useful.
Manifest command, config, Settings section, wizard step, doctor check; client calls `auth.test`, `users.list`, `users.conversations`, `conversations.open`, `chat.postMessage`, `chat.getPermalink`; the cache; the Send modal from `>` and the palette with recents and the item's people; the share log and "Shared on Slack" in the ticket detail and merge request panel. Tests: the client against `wiremock`, the modal through `update`, `message_for` and `people_for` as unit tests, snapshots of the modal and the preview.

**S2: the view.** Read and answer.
Conversation list with what is new, history and threads, posting and replying, references opening in Kanso, `o`, `c`, `/`.

**S3: aware.** Slack comes to you.
Notifications for DMs and mentions, Dashboard entries for "asked on Slack" (a DM or mention naming one of your tickets or merge requests), "Discussed on Slack" via `search.messages` in the ticket detail and merge request panel.

## 5. Open questions

1. **Can you create and install an app in the workspace?** Many workspaces need an admin to approve a new app. If not, S1 cannot start; ask the admin with the manifest in hand.
2. **Post as yourself or as a Kanso bot?** The plan says yourself (user token): no bot to invite, and colleagues see a message from you. A bot is possible but needs inviting into every channel and a DM channel per person.
3. **How deep should the view go?** A full read-and-reply client (S2 as written), or lighter: what you shared, DMs and mentions only.
4. **Tab order.** Slack as Alt+5 moves Settings to Alt+6; or Slack after Settings as Alt+6.
5. **Message style.** One line with the link and title (planned), or a richer Block Kit card with status, pipeline and approvals.

## 6. Risks

- **Unread counts.** The public API gives `last_read` per conversation, not Slack's own unread badges; "new since you last read" is computed from it, and may differ slightly from the Slack app.
- **Acting as you.** A user token can post anywhere you can. Sending only ever happens on `⏎` in the modal, and every send is logged (what and where, not the text).
- **Big workspaces.** `users.list` pages through everyone; cached and refreshed in the background, never on the key press.
- **Escaping.** Ticket titles with `<`, `>` or `&` break mrkdwn links unless escaped; `message_for` is tested on them.
