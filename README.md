# Kanso

[![AUR kanso-tui-bin](https://img.shields.io/aur/version/kanso-tui-bin?label=kanso-tui-bin)](https://aur.archlinux.org/packages/kanso-tui-bin)
[![AUR kanso-tui-git](https://img.shields.io/aur/version/kanso-tui-git?label=kanso-tui-git)](https://aur.archlinux.org/packages/kanso-tui-git)

A fast, keyboard-driven terminal cockpit that puts your Jira tickets, their GitLab merge requests and Claude Code sessions on one Kanban board.

Built with Rust, ratatui, crossterm and tokio. See [docs/PLAN.md](docs/PLAN.md) for the architecture and milestone plan.

![The board](docs/images/board.png)

`kanso demo` opens Kanso on made-up tickets and merge requests without connecting to Jira or GitLab, to try the keys or take screenshots. The screenshots in this README come from it.

## Status

- Milestone 1, read-only Jira board with local cache: done
- Milestone 2, Claude Code launcher with git worktrees: done
- Milestone 3, GitLab merge requests: done
- Milestone 4, search, Jira comments and in-app chat with Claude: done
- Milestone 5, settings screen, notifications, `kanso doctor`, keyring tokens, configurable keys, ASCII mode and packaging: done
- Slack, sending tickets and merge requests (S1 in `docs/SLACK.md`): done
- Slack view, reading and answering conversations (S2): done

## Getting started

**Arch Linux and Omarchy:** install from the AUR with any AUR helper, the prebuilt [`kanso-tui-bin`](https://aur.archlinux.org/packages/kanso-tui-bin) or [`kanso-tui-git`](https://aur.archlinux.org/packages/kanso-tui-git), which builds the latest commit:

```sh
yay -S kanso-tui-bin
kanso
```

**Other Linux on x86_64:** each [release](https://github.com/koenhendriks/kanso/releases) has a `kanso-<version>-x86_64-linux.tar.gz`; put the `kanso` in it on your `PATH`. It needs the D-Bus library (`libdbus-1-3` on Debian and Ubuntu).

**From source:**

```sh
cargo install --git https://github.com/koenhendriks/kanso --locked
```

From a checkout, `cargo install --path . --locked` does the same, and `makepkg -si` in `packaging/aur/kanso-tui-git` builds and installs the Arch package. Building needs the D-Bus headers for the system keyring: `dbus` on Arch, `libdbus-1-dev` and `pkg-config` on Debian and Ubuntu.

On first start Kanso asks for what it needs: your Jira site, email and an [API token](https://id.atlassian.com/manage-profile/security/api-tokens) (stored in the config file or the system keyring, read from a command such as `pass show jira`, or taken from an environment variable), then lets you pick your board from a list, asks for your team (on sprint boards) and optionally adds a repository. Answers go to `~/.config/kanso/config.toml` (mode 600); later starts skip straight to the board, and the setup only returns for settings that are missing or no longer work. If no repository is configured when you press `c`, Kanso asks for one then.

`config.example.toml` documents every option for hand editing. `kanso config check` tests the config without starting the TUI.

There is one Kanso at a time. `kanso` runs in a tmux session of its own (`tmux -L kanso-ui`, without a status line or prefix key, so it looks like any other terminal program), and starting `kanso` again, in the same or any other terminal, brings back the one that runs, moving it there. On Hyprland (Omarchy), when Kanso already shows in a window, starting it again (from the app launcher, a key binding or a shell) focuses that window instead, and the new terminal closes; `kanso --take` moves it to the new terminal anyway. The terminal's title is `kanso` while it shows Kanso. `Ctrl-z` leaves it running in the background; so does `q` while it has its tray icon (see below), otherwise `q` quits it. Without tmux, or with `kanso --here`, it runs in the terminal it was started from, as before. If Kanso ever stops with an error, the error stays on screen until the next `kanso` starts it anew.

While Kanso runs in its session it has an icon in the desktop's tray (Waybar, Omarchy's bar and most panels show one; Omarchy's keeps new icons behind its arrow until you pin them). A click brings Kanso to the front: the window that shows it, or a new terminal (`xdg-terminal-exec`, else `$TERMINAL`) when none does. Its menu has Go to Kanso (Open Kanso when no terminal shows it), Restart Kanso and Quit Kanso. Restarting quits and starts Kanso again in the same window, so a newly installed version takes over; "Restart Kanso" in the palette (`Ctrl+K`) does the same. Quitting from the tray quits even with unsaved settings. With the icon up, `q` closes the terminal and Kanso keeps running behind the icon, so its notifications still come; Quit Kanso in the tray's menu, or in the palette, quits it. `quit_to_tray = false` under `[ui]` ("q hides to the tray" in the settings) makes `q` quit again. `tray = false` (Tray icon) leaves the icon out, and `q` then quits.

Kanso can start when you log in: `start_at_login = true` under `[ui]` ("Start at login" in the settings) writes an autostart entry, `~/.config/autostart/kanso.desktop`, which GNOME and KDE run at login, and Hyprland, Sway and others through systemd's xdg-autostart-generator (Omarchy does). It starts Kanso behind its tray icon, without a window, so by the time you open it the board has synced and the [daily summary](#dashboard) is written; `kanso` or a click on the icon shows it. `start_minimized = false` ("Start in the tray") opens it in a terminal at login instead. Turning the setting off removes the entry.

The board is cached in `~/.cache/kanso/cache.sqlite`, so later starts show it immediately and refresh in the background. Logs go to `~/.local/state/kanso/kanso.log` (`KANSO_LOG=kanso=debug` for more).

## Onboarding

The first start walks through everything Kanso needs. Each step is saved as soon as it succeeds.

**1. Connect to Jira.** Your site (`yourcompany`, the domain, or a pasted board URL all work), email and API token. The token can live in the config file, come from a command such as `pass show jira`, or from an environment variable. Kanso tests the login before saving anything.

![Connect to Jira](docs/images/onboarding-1-connect.png)

**2. Pick your board.** Every board your account can see, filterable by name, project key or id.

![Pick your board](docs/images/onboarding-2-board.png)

**3. Your team (optional).** On sprint boards, the active sprints are listed and the ones matching your team are marked as you type. Skipped for kanban boards. A further step then picks the team's backlog sprint, preselecting "<team> Backlog".

![Your team](docs/images/onboarding-3-team.png)

**4. Add a repository (optional).** The checkout Kanso creates worktrees in when you press `c`. Tab completes paths; leave it empty to skip and Kanso asks again the first time you need it. More repositories are added later under Repositories in [Settings](#settings).

![Add a repository](docs/images/onboarding-4-repo.png)

**5. Connect to GitLab (optional).** Your GitLab and a token with the `read_api` scope; with `glab` installed its token is used. Leave the site empty to keep GitLab off.

**6. Log in to Slack (optional).** The token and `d` cookie of your Slack login in the browser, so Kanso can [send to Slack](#slack) as you. Leave both empty to skip; `kanso slack login` asks again later.

## Teams and sprints

When several teams share a board, their sprint names usually say which team they belong to ("Otter Sprint 42", "Birch Sprint 42"). Set `team = "otter"` under `[jira]` (the setup asks for it) and Kanso shows the active sprints whose name contains your team. `S` switches to all active sprints and back. If no active sprint matches, the board shows every sprint and the status bar says so.

Each team also keeps an inactive sprint as its backlog ("Otter Backlog"). Its tickets appear in a lane at the bottom of the board, below the unassigned tickets. Kanso looks for "<team> Backlog" by default; set `backlog_sprint` under `[jira]` for a different name, or `""` to hide the lane. The setup offers the board's inactive sprints to pick from.

The Unassigned and Backlog lanes fold away with `u` and `b`; Kanso remembers which ones you folded. When the lanes do not all fit, the lane you are in gets the room it needs and the others keep a row each; a lane's line says how many cards it hides in each column (`+3 more`).

## Tickets

`Enter` on a card opens its action menu: open the details, move the ticket to another status, assign or unassign yourself, start Claude, create its worktree, open it in Jira, copy its link, and (when it has a merge request) show it, copy its link, assign it to you, add you as a reviewer or give a review verdict. Each item's key picks it directly; `t` opens the menu with "Move to" unfolded.

![The action menu on a ticket](docs/images/action-menu.png)

`Enter` twice opens the ticket's details, in a side panel next to the board on wide terminals: its merge requests with their open review threads and failed jobs, the description and the latest Jira comments. `l` moves onto these sections.

![A ticket's details beside the board](docs/images/ticket-detail.png)

## Dashboard

Kanso opens on the Dashboard (Alt+1): what needs you now, in sections. With the [Calendar](#calendar) set up, a line above them names today's meeting under way, or the next one and how soon it starts; `J` joins it.

- **Claude is done**: a running Claude session finished its turn and waits for you, a row for each, by the name it has in Claude Code (also after `/rename`). Kanso reads the end of the session's transcript (`~/.claude/projects/…`) every few seconds and checks Claude Code's own status, so a session still busy (a background agent it waits on, or a permission prompt) counts as working, not done.
- **Claude is working**: a ticket of yours a Claude session is running on right now (started with `c` on the ticket), its turn not finished. It shows as "in progress" and needs nothing from you; when the turn ends it moves to Claude is done, and such a ticket is not listed again under Your tickets.
- **Your merge requests**: threads that wait for your reply (unresolved, and the last comment is not yours; before the threads are loaded it says how many are open), a failed pipeline, conflicts, approved and ready to merge, or a draft with a green pipeline that can probably be marked ready. Drafts are left out of the failed and conflict items.
- **Reviews**: merge requests waiting for your review, and teammates' merge requests short of approvals, that you have not approved.
- **Your tickets**: tickets of yours in progress without a merge request yet.

![The Dashboard](docs/images/dashboard.png)

Above the sections (beside them on a wide terminal) the **daily summary** says what to focus on today: a headline for the day, then what to work on, most important first, each with a priority (HIGH, MED, LOW), the kind of work (`review` for someone else's merge request, `mr` for your own, `dev`, `jira`, `mail`, `slack`, `meeting`, `other`), a line on why and the tickets, merge requests, meetings or people it is about, then today's meetings still to come with what to prepare, and what can wait. Claude writes it once a day, about a minute after Kanso starts and Jira has synced (not before 05:00), from what Kanso knows: the Dashboard's items and why they are there, your tickets, your merge requests (with whose turn it is in their review threads: ones you answered wait on the reviewer) and reviews, the unread messages of Slack direct messages and mentions, the mail in your inbox (unread or flagged, and read mail from the last two weeks, with the start of its text, so a mail asking you to do something stays on the list until you archive it), and today's meetings. It runs `claude -p` with your own Claude Code sign-in, without tools, MCP servers or your settings, so it costs a few thousand tokens and takes about half a minute; it is kept for the day, also across restarts. `Tab` gives it the keys, on its first item as a whole: `↑`/`↓` (`k`/`j`) move between the items, `→`/`←` (`l`/`h`) go to one of the item's references and back to the whole item. `c` on a whole item starts Claude on all of it, with every ticket, merge request and mail it is about in the prompt (`summary-item.md`), in the worktree of the first one; `Enter` opens its first reference. The references are the tickets, merge requests and mail senders it names (in the accent color; people, channels and times are grey and passed over), and the Dashboard's keys act on the selected one, as on an item in the list (a mail sender: `Enter` opens their mail in the Mail view, `c` starts Claude on it): `Enter` opens a merge request in its panel beside the list and a ticket in its detail on the board, and `c`, `s`, `o`, `y`, `Y`, `O`, `A`, `R`, `v`, `f`, `i` and the palette work on it too. On a whole item those keys work when it has one such reference; with several, pick one first. The palette finds the items by their title as well. `Tab` or `Esc` gives the keys back to the list. `S` writes it again (also "Write today's summary again" in the palette), `z` folds it to its first item and back. Under Daily summary in [Settings](#settings) it can be turned off, and its model (`opus` by default) and effort (`medium`) changed, applying from the next one; what Claude is asked is the prompt file `prompts/daily.md`, which Settings opens too. Should it fail (not signed in to Claude Code, say), the box says why and `S` tries again; on its own it tries once a day.

`Enter` on a merge request opens its side panel next to the list, the same panel as in the Merge requests view with the same keys (`h` or `Esc` closes it). A ticket opens in its detail on the board, and a finished Claude session in the [Claude view](#the-claude-view). `c` starts Claude for it, `s` shows its Claude sessions, `o` opens it in the browser, and `p` groups each section's merge requests by project, as in the Merge requests view (it is one setting for both; the project with the most pressing merge request comes first). The cursor stays on its item when the list changes.

`i` ignores the selected ticket or merge request: it leaves the Dashboard, the board and the Merge requests view, and stops notifying, until you bring it back under Ignored in [Settings](#settings). `i` does the same on a board card (also in its `Enter` menu) and on a merge request in the Merge requests view. An ignored merge request still shows on its ticket's card and in the ticket's detail.

## Merge requests

With GitLab connected (the setup asks once; it prefills the host from your repo's remote and reuses `glab`'s token), every card shows its merge request on the bottom border, next to the assignee:

```
╰──────── !482 ✓ 1/2 ✎2 · KH ╯
```

`!482` is the merge request, then the pipeline (`✓` passed, `✗` failed, `●` running, `○` pending), approvals given/required, and unresolved review threads (`✎`). `draft` and `⚠` (conflicts) appear when they apply; `+1` means the ticket has more merge requests. Merged and closed ones say so.

A ticket's merge requests come from two places: Jira's development panel (the GitLab for Jira integration), and branches or titles that mention the ticket key. Merge requests Jira links in projects Kanso does not watch are fetched as well.

- The ticket detail lists each merge request with its open review threads (file and line) and failed jobs, then the description, and ends with the ticket's latest Jira comments. `M` writes a comment on the ticket in view (here, on the board, the dashboard and the merge requests' ticket), in Markdown: `Ctrl+S` sends it, `Esc` drops it, and one Jira refuses comes back to edit. `l` moves onto these sections: `Enter` on a section title folds or unfolds it (for every ticket), on a thread or failed job opens it. Images in the description render inline, fetched with your Jira token (the terminals that show merge request images show these too).
- `O`, or "Open merge request" in the `Enter` menu, shows the merge request in the Merge requests view (Alt+3). A merge request that is not yours or waiting for your review is pinned on top of the list.
- The Merge requests view lists your open merge requests, the ones waiting for your review, the ones you requested changes on (Waiting for update), the ones you already approved (Approved by me), your teammates' merge requests that are out of draft but still short of approvals (Team, needs approval) and your last 5 merged ones (Recently merged; `⏎` on "load more" fetches 5 more). The side panel shows the selected one: pipeline, approvals and who gave them, assignees, reviewers, its description, open review threads and failed jobs. `\` goes to the ticket, `o` opens the merge request in the browser. Web addresses and Markdown links anywhere in Kanso are terminal hyperlinks: Ctrl-click opens them (in a terminal that supports OSC 8 links, such as Ghostty, kitty or WezTerm).
- In an open review thread (from the side panel, the Dashboard or a ticket's detail) `r` writes a reply in an editor over the thread (`Ctrl-s` sends, `Esc` cancels) and `x` resolves the thread. Both show at once; when GitLab refuses, the thread is fetched again as GitLab has it.
- Teammates are the other assignees of tickets in your team's sprints (the whole board without a team). Their merge requests are the ones linked to their tickets, and the ones in watched projects written by someone with a teammate's name; `c` on one starts a review.
- `⏎` (or `l`) focuses the side panel. Description, Open threads and Failed jobs are sections you fold and unfold with `⏎`; description and threads start folded. `d` jumps to the description and `t` to the open threads, unfolding them. `j`/`k` move between section headers and the threads and jobs of unfolded sections; a long description scrolls with them, line by line, before they move on. `Ctrl-d`/`Ctrl-u` scroll by half a page. Each open thread shows its first message and its replies, the replies indented behind a line, and its header names who replied (up to three). `⏎` on a thread opens it with all its replies; on a failed job, the end of its log (fetched only then, in its own colors). `h` steps back one level at a time. The ticket view navigates its merge requests' threads and jobs the same way (`l`).
- Images in the description show in the panel once it is unfolded (they are fetched then, with your GitLab token). Each one is a row: `⏎` shows it as large as the view allows, `j`/`k` step to the next or previous image, `Esc` goes back. Kanso asks the terminal what it can draw: Ghostty and kitty get real images (inside tmux this needs `set -g allow-passthrough on`), sixel and iTerm2 terminals work too, anything else gets a coarser half-block rendering.
- Merge requests link to tickets mentioned in their branch or title, and to the ones Jira's development panel lists. Tickets mentioned in the description count only when the branch names no ticket: a branch's ticket is the one the merge request is for, the others are related work.
- `p` groups every section by project (riverfront, infra, ...) and back; Kanso remembers the choice.
- `i` ignores the selected merge request, in every section and on the Dashboard, until Settings brings it back.
- `v` gives your review verdict on someone else's merge request, as GitLab's own Approve or Request changes (`a` or `x` in the popup). It works on the merge request in view (the one `O` shows) in every view, in the palette (`Ctrl+K`), and in a board card's `Enter` menu when the ticket has one open merge request by someone else. Requesting changes moves it to Waiting for update. It goes back to Waiting for my review once the author comments after your last note (the Dashboard then says your requested changes were answered; another reviewer's comments do not count), or when the author re-requests your review, which clears the requested changes in GitLab.
- `c` starts Claude on the merge request's branch, in the repo whose `origin` is the merge request's project: on your own merge request to pick up its review feedback, on someone else's to review it, on a review thread to address or answer that thread, on a failed job to fix it (see [Claude Code sessions](#claude-code-sessions)).
- `\` opens the merge request's ticket, also when the board's filters hide it or it is not on the board at all; such tickets are fetched from Jira when first opened.

![The Merge requests view with a merge request's open threads](docs/images/merge-requests.png)

GitLab is polled every 30 seconds, every 10 while a pipeline you are watching runs.

## Command palette

`Ctrl+K` searches everything, from any view: tickets (the board, the backlog and tickets opened from elsewhere), merge requests, reviews, Claude sessions (also the ones Kanso did not start), review threads and failed jobs of the merge requests whose details are loaded, settings and prompt files, ignored items, commands, Slack channels and people you have a direct message with (not group messages, which would list every group a person is in; `Enter` opens the conversation in the Slack view, `m` writes in it, `o` opens it in the Slack app), and the meetings of the weeks the [Calendar](#calendar) has loaded, by subject, place or organizer (`Enter` opens one in the Calendar, at its week). Words match as typed, in any order; a full key or reference (`ORB-17823`, `riverfront!8272`) comes first. From two typed characters on, Kanso also searches all of Jira and all of GitLab's merge requests, after a short pause in typing, and lists what they find that it does not have yet, marked "in Jira" or "in GitLab": a reference by the project's own name (`api!129`, without its group) is looked up in the projects of that name, and a bare merge request number (`!8303` or `8303`) is looked up in every GitLab project Kanso knows of (those of the merge requests it has and the ones Jira links to tickets), listed before GitLab's text search, which only matches titles and descriptions.

A first character narrows the search: `>` commands, `#` tickets, `!` merge requests (with reviews and failed jobs), `@` Claude sessions, `?` review threads. An empty search lists what is in view first (the selected ticket, merge request, Claude session, thread, failed job, Slack conversation, Sentry issue, mail conversation or meeting, with the merge request and ticket it belongs to), then what you used the palette on lately, then the commands, so `Ctrl+K` then `Tab` gives every action on what you are looking at.

`Enter` does the obvious thing with the selected result: open a ticket's detail, a merge request's panel, a thread, a failed job's log, a session in the Claude view, a setting on the Settings screen, run a command. `Tab` (or `→`) lists everything that can be done with it instead, such as moving or assigning a ticket, starting Claude or a chat, its worktree, its sessions, its merge request, copying its link or its merge request's link (as rich text), assigning its merge request to you or adding you as its reviewer, approving it or requesting changes, replying to or resolving a thread, finishing a session, ignoring or bringing back an item, accepting (`a`), answering tentative (`t`) or declining (`d`) a meeting at once, for its whole series too (`A`/`T`/`D`), answering it with a note (`x`), joining it (`J`), opening it in Outlook (`o`) or copying its link (`y`); pick one with `Enter` or with the key the views use for it. `Esc` steps back, then closes.

The commands include going to each view, refreshing, the board's scope, team, lanes and preview, grouping merge requests by project, help, suspending and quitting, and creating Jira tickets: a "Create epic", "Create story", "Create bug" and so on for every issue type of the board's project. Typing `bug Coupons ignore case` (with or without `create` in front) puts that type first with the rest as the summary. Its form asks for the summary, a Markdown description, labels, whether to assign it to you and the sprint (the team's backlog, its active sprint or none); `Tab` moves between them and `Ctrl-S` creates the ticket, after which the board refreshes and its detail opens. When the issue type requires fields the form does not have, the form names them and `Ctrl-O` opens Jira's own create screen.

`Ctrl+K` opens it from a Claude session in the Claude view too (Claude's own `Ctrl+K`, delete to the end of the line, is not available there); while a text field has the keys, `Ctrl+K` is the field's.

## Slack

`f` sends the ticket or merge request in view to someone or a channel on Slack, as you: from the board, the ticket detail (a selected thread or failed job sends its merge request), the Dashboard, the Merge requests view and the Claude view, and from the palette ("Send to Slack…" on every ticket, merge request, thread, job and session). A popup lists where it can go: before you type, who you sent to lately and the people on the item (assignee, reporter, the merge request's author, reviewers and assignees, found on Slack by username, email or name), then every channel you are in and everyone in the workspace; typing searches them all. `Enter` sends one line, such as `SHOP-142 Export invoices as CSV (In Review, Robin Vos)` with the key linking to the ticket, or `storefront!476 Round VAT per invoice (pipeline failed, 1 approval left)`; the bottom of the popup shows it. `F` does the same but opens the message in an editor first, to change or add to it (`Ctrl-s` sends, `Esc` goes back to the recipients).

Where something was sent shows in its ticket detail and merge request panel ("Slack  #otter-dev, 04 Dec 09:12" with a link to the message).

No Slack app is needed: Kanso uses the session of your own Slack login in the browser, a token (`xoxc-…`) and the `d` cookie. `kanso slack login` (or the last step of the setup) asks for both, checks them and keeps them in the system keyring. To find them, open your workspace in the browser and its developer tools: the token is the `token` form value of any request to `/api/` in the Network tab, the cookie is the value of `d` under Cookies in the Application (Chrome) or Storage (Firefox) tab. They stay valid as long as that browser session: after signing out of Slack there, run `kanso slack login` again. The pair is as good as your password for Slack, so it is only ever sent to slack.com and never logged. People and channels are cached and refreshed once a day. `docs/SLACK.md` has the plan.

### The Slack view

Alt+5 lists your direct messages, group messages (named by the others in them) and channels, each section with the latest activity first; what you have not read is bold, with the number of mentions and direct messages beside it. `Enter` opens a conversation beside the list: its latest messages, newest at the bottom, with names, links, code, emoji and images shown as in the rest of Kanso, and how many replies a thread has. A line with the day goes above each day's first message, and a line ending in New above the first message you had not read when you opened it (one line for both when they meet), as in Slack. Everything with unread messages is gathered on top, under Unread, whatever section it belongs to, and goes back to its own section once read. Under it, Recent holds the five read conversations with the latest messages, also from any section; a search keeps them where they are without one. Opening a conversation marks it read in Slack too; `u` marks it unread again, from the selected message on (on the list, from its latest message), and returns to the list, where it waits under Unread. In a thread, `u` marks the thread unread from the selected reply, for Slack's Threads view (Kanso has no list of threads itself). `j`/`k` move between messages and the images in them; the selected message has a box around it, and the view scrolls only once the box would leave it. `Enter` on a message opens a menu of what can be done with it, each with its key: open or reply in its thread, write in the conversation, edit or delete it (your own), mark unread, Claude, its ticket or merge request, open it in Slack, copy its link. `l` opens the thread straight away. `Enter` on an image opens it full size over the view (`j`/`k` there step through the conversation's images), as in the merge request panel; `Esc` goes back.

Your own groups go between Unread and Direct messages, Group messages and Channels, as sections like the board's Unassigned and Backlog lanes: `a` on a conversation puts it in a group, picked from yours or a new one by the name you type, and `x` takes it out again (on a group's title, `x` removes the group). `Enter` on any section's title folds it; a folded section shows how many conversations it holds, or its unread mentions. `/` looks in folded sections too and keeps the sections apart, so a search for a person shows the direct message with them on its own, above the group messages they are in. Groups are kept in the config as `[[slack.groups]]` (see `config.example.toml`), so they can be edited by hand too.

A conversation and a thread have a message box at the bottom. `j` past the newest message (or `m`) puts the keys in it, `r` replies in the selected message's thread; `Enter` sends it, as you, and the box stays for the next one. `Shift+Enter` starts a new line, `Esc` (or `↑` on its first line) goes back to the messages and keeps what you wrote, `Ctrl-c` clears it. `@handle` and `#channel` of people and channels Slack knows become mentions, `@here` notifies the channel. `e` edits a message of yours in the same box (mentions show as `@handle` again), `d` deletes one after asking. While the view is open, the conversation shown is checked for new messages every few seconds and the list every half minute.

A message that names a ticket (`SHOP-142`) or merge request (`storefront!476`, or its link) works like it in the rest of Kanso: `\` opens the ticket, `O` the merge request, `Y` copies the ticket's link, `f` sends it on. `y` copies the message's own link, `o` opens it in the Slack desktop app, at the message, `/` filters the list by name and `c` starts Claude on the conversation or thread (see [Claude Code sessions](#claude-code-sessions)).

## Calendar

![The calendar week as a grid](docs/images/outlook.png)

Alt+6 shows the Calendar, your Microsoft 365 (Outlook) calendar, this week as Outlook on the web shows it: a column per day (Monday to Friday, and Saturday or Sunday when they have something), the hours down the side and each meeting a block over its time with its subject, time and place as far as it has room. Meetings that overlap share their day side by side, all-day events sit in a row over the hours, and the block's edge shows how it shows: the accent for busy, blue for tentative, gray for free or cancelled (struck through), magenta for out of office. The hours fit the screen from 8:00 to 18:00 (wider when a meeting falls outside them); a short terminal scrolls to the working day and to the selected meeting. In the current week a red line across today marks the present, with the time in the hour column. `h`/`l` step to the meeting on the previous or next day nearest in time, `j`/`k` through the meetings in time order.

`w` switches to the agenda and back, and Kanso remembers which you used: this week's meetings as a list grouped by day, with the time, the subject, the location, an `(online)` mark for a Teams meeting and a `[free]`, `[tentative]` or `[out of office]` tag where it is not a plain busy block. There a meeting under way gets a red box with the time in its border, and between meetings a red line with the time shows where now falls; `l` opens a meeting and `h` closes it.

In both the cursor starts on the meeting under way or the next one, `H`/`L` step to the previous or next week, `t` jumps back to this week, `J` joins the selected Teams meeting (in the Teams app when one opens `msteams:` links, such as Teams for Linux, else in the browser), `o` opens its day in Outlook on the web and `/` filters by subject or location. `Enter` drops a menu down from the meeting, as on the board: open its details, accept, answer tentative or decline it (`a`, `t`, `d`, and `A`/`T`/`D` for the whole series), answer with a note (`x`), join it (`J`), open it in Outlook (`o`) or copy its link (`y`); `j`/`k` and `Enter` or an item's key pick, `Esc` closes it. Its details open beside the week (over it on a narrow terminal; `l` opens them at once in the agenda): when, where, how it shows and its description, which `Ctrl-d`/`Ctrl-u` scroll; `j`/`k` there step to the next or previous meeting and `Esc` closes it. Read over Exchange (below), it also shows the organizer, your answer and everyone invited with theirs (✓ accepted, ? tentative, ✗ declined), and the agenda tags an invitation you have not answered, or answered tentative or declined. `c` does nothing here.

`x` answers the selected invitation: `a` accept, `t` tentative, `d` decline, and for a meeting in a series `A`/`T`/`D` for the whole series; `n` first adds a note to the organizer. The answer shows at once, goes to the organizer by mail as Outlook's does, and goes back if Exchange refuses; a declined meeting leaves the calendar. The same answers are in the meeting's `Enter` menu and in the [command palette](#command-palette): `Ctrl+K`, `Tab` on the meeting in view, then `a`, `t` or `d`.

`p` shows a colleague's calendar in place of yours, for as long as you look at it. Type a name or email address: people from your meetings and those you looked at before show at once, the rest of your organization's directory after a short pause, and `Enter` opens the one picked at the week in view, their name in the header. Everything moves as in your own calendar (`h`/`l`, `H`/`L`, `t`, `w`, `/`), `J` joins an online meeting whether you are invited or not, and `x` answers a meeting that is in your calendar too: your own invitation, never theirs. `Esc`, or going to another view, brings your own calendar back as you left it; nothing of theirs is kept. How much you see is up to them: a calendar not shared with you shows only when they are busy, with nothing to join or open, and a private meeting stays private. This needs the calendar over Exchange (below), not a feed.

A few minutes before each meeting a desktop notification reminds you of it: `remind_minutes` under `[outlook]` (default 5, 0 for none), and `"meeting"` under `[notifications]` like the other kinds (Meeting soon in Settings). Out-of-office blocks, all-day events and cancelled meetings are left out of the reminders and the Dashboard line. This week is fetched in the background from the start, for both, whether the view is opened or not. The palette's "Join the meeting under way or next" (and "Go to Outlook") work from any screen.

A week shows at once from what Kanso already has of it and refreshes behind it ("updating" in the header, then the time it was updated): this week is cached between runs, other weeks for as long as Kanso runs. While the view is open, the week in view is refreshed every two minutes (`outlook_interval_secs` under `[sync]`).

No app registration or admin consent is needed. With mail signed in (`kanso mail login`, see Mail) Kanso reads the calendar over Exchange Web Services with that same sign-in: attendees, answers and `x`. Microsoft switches EWS off in Exchange Online on 1 April 2027; after that, or whenever Exchange fails, Kanso reads a published iCalendar (`.ics`) feed instead, the "Publish a calendar" link Outlook gives you, which carries no attendees or answers and cannot be answered from. `kanso outlook login <url>` (or the setup) checks the feed and keeps its URL in the system keyring; the URL grants read access to the calendar, so it is only ever sent to the feed's host and never logged. `source` under `[outlook]` (Calendar from, in Settings) picks `auto` (Exchange, else the feed), `ews` or `feed`; `kanso doctor` says which one answers. `docs/OUTLOOK.md` has the design.

`kanso outlook events` lists the week's meetings (`--week YYYY-MM-DD`, `--weeks N`, `--full` with descriptions, `--json` with ids, attendees and answers), and `kanso outlook respond <id> accept|tentative|decline` answers one (`--note`, `--series`), so Claude can answer "accept tomorrow's team meeting" too; the `kanso-mail` skill and Kanso's mail folder explain both.

## Colors

On [Omarchy](https://omarchy.org) Kanso uses the active theme's palette and follows theme switches while it runs. Elsewhere it uses your terminal's colors, so it matches whatever terminal theme you have. Set `theme = "terminal"` under `[ui]` to always use the terminal's colors.

For a font without box-drawing characters and arrows, `ascii = true` under `[ui]` draws borders, arrows and marks in plain ASCII.

## Keys

| Key | Action |
|---|---|
| `Alt+1` to `Alt+9`, `Alt+0` | switch view: Dashboard / Board / Merge requests / Claude / Slack / Calendar / Sentry / Mail / Notifications / Settings (shown as tabs in the title bar). Slack, Calendar (`[outlook]` in the config), Sentry and Mail are there only while turned on (`enabled` in their section, On in the settings); the numbers follow the tabs shown, so the Alt+numbers in this README are those with everything on. Settings is always Alt+9, so with every view on Notifications is Alt+0. Turning one off in the settings takes it away at once, with its keys (`E`, `f`/`F`, `J`) and palette entries; turning one on applies after a restart |
| `[` / `]` | the previous / next view, wrapping around |
| `Alt+←` / `Alt+→` | back to where you were, and forward again, as in a browser: each view, ticket, merge request panel, Claude session, Slack conversation, meeting, Sentry issue or mail thread you open is a step; moving through a list is not. Going somewhere new after going back drops what was ahead. Also in the palette, and as `kanso back` / `kanso forward` for a mouse's side buttons (see below); in a Claude session `Alt+←`/`Alt+→` go to Claude |
| `h j k l` / arrows | move between columns and cards; `j`/`k` also stop on each lane's title, where `Enter` folds or unfolds the lane |
| `g` / `G`, `Ctrl-d` / `Ctrl-u` | first / last card, half page |
| `Enter` | action menu: open details, move to another status, Claude, worktree, open in Jira or the merge request (`Esc` closes, `Enter` twice opens the details; on wide terminals they open in a side panel next to the board) |
| `t` | the action menu with "Move to" open; pick a status with `j`/`k` and `Enter`, or its number |
| `H` / `L` | move the ticket to the previous / next board column, when Jira has a transition into it |
| `/` | filter the list in view as you type, with nothing opened beside it. On the board fuzzy, on key, summary, labels, components and assignee; on the Dashboard, in the Merge requests and Claude views and in Settings every word must appear in what the row shows (title, reference, project, author, branch, session label, setting name). `Enter` keeps the filter, `Esc` clears it; each view keeps its own, and opening an item the filter hides clears it |
| `Enter` then `a` | assign the ticket to yourself (also when someone else has it), or unassign yourself |
| `Enter` then `s` | on a backlog ticket: assign it to yourself and move it into your team's active sprint |
| `Enter` then `y` / `Y` | copy the link to the ticket / to its parent (when it has one); `wl-copy`, `xclip`, `xsel` or `pbcopy` do the copying, otherwise the terminal (OSC 52) |
| `p` | toggle preview pane |
| `m` | cycle Mine + unassigned / Mine / All |
| `P` | All, with a lane per person (you first, then by name, then Unassigned); `P` again shows one lane. Folded lanes are remembered |
| `S` | toggle your team's sprint / all active sprints; on the Dashboard, write the [daily summary](#dashboard) again |
| `Tab` | on the Dashboard, select the items of the [daily summary](#dashboard), and with `→` the tickets and merge requests they name, to act on them as on the list's items; `Tab` again returns to the list |
| `u` / `b` | fold or unfold the Unassigned / Backlog lane |
| `r` | refresh now |
| `c` | start Claude Code for what is focused: the ticket, a merge request, a review thread or a failed job (resume or start a new session if one exists); it opens in the Claude view |
| `s` | the Claude view on the ticket's (or its merge requests') or the merge request's latest session, opened when it runs |
| `C` | the same, with the prompt, the directory, the model and the effort opened for editing first (`Ctrl-s` starts, `Ctrl-d` clears, `Tab` moves on, `←`/`→` pick a model or effort, `Esc` cancels) |
| `Ctrl-c` / `Ctrl-Shift-c` | as `c` / `C`, but you stay on the view you are on while Claude starts; the status bar says when it runs, and `s` or the Claude view shows it. Many terminals copy with `Ctrl-Shift-c` and keep it to themselves, see [Claude Code sessions](#claude-code-sessions) |
| `a` | chat with Claude about the ticket or merge request, inside Kanso (see [Chat](#chat)) |
| `w` | create or reuse the ticket's worktree without starting Claude |
| `o` | open the ticket in the browser |
| `y` | copy the link to the merge request in view (the same one `O` shows) as rich text, its title linking to it, so it pastes as a link in chat, mail, Jira and GitLab, and as the bare address in a terminal: in the Merge requests view and its panel, threads and failed jobs, the ticket detail, the Claude view, and on the Dashboard (where a ticket row copies the ticket's address). On the board, the ticket menu has it under `m`; the palette has it for merge requests, tickets, sessions, threads and jobs. On Linux a small `kanso serve-link` process keeps it on the clipboard, also after Kanso quits, until something else is copied |
| `Y` | copy the address of the ticket in view: the selected ticket, the selected merge request's or Claude session's ticket; on the board, in the ticket detail, on the Dashboard, in the Merge requests view (with its threads and jobs) and in the Claude view. In the palette every entry that belongs to a ticket or a merge request has "Its ticket", "Copy its ticket's link", "Its merge request" and "Copy its merge request's link" |
| `O` | show the merge request in view in the Merge requests view: on the board and in the ticket detail the ticket's (in the detail, the one of the selected thread or failed job), on the Dashboard the selected one or its ticket's, in the Claude view the session's (or its ticket's first), in the palette on a ticket, session, thread or job |
| `A` | add yourself as an assignee of the merge request in view on GitLab (the same one `O` shows), from every view, the board's ticket menu and the palette; keeps the others, and the panel shows "Assigned" |
| `R` | add yourself as a reviewer of the merge request in view, the same way (every view, the ticket menu, the palette); keeps the existing reviewers, shown on the panel's "Reviewers" line |
| `v` | give your review verdict on the merge request in view, as GitLab's Approve or Request changes: from every view, the board's ticket menu and the palette |
| `f` / `F` | [send to Slack](#slack): the ticket or merge request in view, as one line, or (`F`) with the message opened for editing first |
| `i` | ignore the ticket (on the board), or the selected item on the Dashboard and in the Merge requests view: it no longer shows there or notifies; Settings lists what is ignored |
| `Ctrl+K` | the [command palette](#command-palette): search everything, act on it, create Jira tickets |
| `?` | every key of the screen you are on |
| `Ctrl-z` | leave Kanso running in the background; `kanso`, in any terminal, brings it back (with `--here`, it suspends like a shell job and `fg` brings it back) |
| `q` | quit; with the tray icon, close the terminal and leave Kanso running behind it |

A mouse's back and forward buttons cannot reach a terminal program, so let the desktop run `kanso back` and `kanso forward` (they tell the running Kanso, whatever has its keys) while the Kanso window, titled `kanso`, has focus. On Hyprland (Omarchy), in `~/.config/hypr/bindings.lua`:

```lua
local function kanso_focused()
  local window = hl.get_active_window()
  return window ~= nil and window.title == "kanso"
end
o.bind("mouse:275", "Kanso: back", function()
  if kanso_focused() then hl.dispatch(hl.dsp.exec_cmd("kanso back")) end
end, { non_consuming = true })
o.bind("mouse:276", "Kanso: forward", function()
  if kanso_focused() then hl.dispatch(hl.dsp.exec_cmd("kanso forward")) end
end, { non_consuming = true })
```

Larger text fields (the prompt of `C`, prompt files, comments, replies, a ticket's description, Slack messages) edit like a basic text editor: `Ctrl` with `←`/`→` moves by word, `Shift` with the arrows, `Home` or `End` selects (add `Ctrl` to select by word), and typing, pasting, `Backspace` or `Delete` replaces or removes the selection. `Ctrl-Backspace` (or `Ctrl-w`) and `Ctrl-Delete` delete a word, `Ctrl-Home` and `Ctrl-End` go to the start and end of the text.

Any of these can be moved to another key under `[keys]` in the config, for example `refresh = "f5"`; the status bar and `?` then show the new key. `config.example.toml` lists the action names.

## Sentry

Alt+7 lists the issues in Sentry, the latest seen first, through the [`sentry` CLI](https://cli.sentry.dev) and its own sign-in (`sentry auth login`): Kanso keeps no Sentry token and works with sentry.io and self-hosted Sentry alike. Each row shows the level (a colored dot), the title, how many events and how long ago the last one, and under it the short id, the culprit and the ticket or merge request that names the issue. Beside the list are the selected issue's details: its status, priority, events and users, when it was first and last seen, release and environment, the request it came from, then its latest event's exceptions, cause first, with your own code's frames and the line each stopped on (library frames folded into a count), and its tags. `Enter` moves into the details to scroll them (`j`/`k`, `Ctrl-d`/`Ctrl-u`), `Esc` back; on a narrow terminal they open over the list.

`/` filters by short id, title, culprit, project or level. `o` opens the issue in Sentry, `y` copies its link, `f`/`F` send it to Slack (its line names the level, events and users; the people of its ticket or merge request come first among the recipients), `r` lists again. `x` resolves or archives it: until it escalates (Sentry unarchives it when its events spike), for a day, for a week or forever; on a resolved or archived issue it reopens it. The new status shows at once and goes back if Sentry refuses. The list refreshes every five minutes (`sentry_interval_secs` under `[sync]`) and is cached between runs; each issue's details are fetched when it is selected, one at a time.

Sentry does not link issues to Jira tickets or merge requests itself, so Kanso links what mentions the issue: a ticket whose summary, description or comments name its short id (`Fixes STOREFRONT-3K`) or its Sentry address, and a merge request whose title, branch or description does (and the merge requests of such a ticket). Those tickets and merge requests show the issues in their details too, a row each under their status (Sentry, with the level, events and when last seen), and `E` there, or on the board, the Dashboard and in the Merge requests, Claude and Slack views, opens the issue in the Sentry view. `\` goes to that ticket, `O` to the merge request, `Y` copies the ticket's link, `M` comments on it, `A`/`R` assign or review the merge request. `c` starts Claude on the issue with `sentry.md`: in the ticket's or merge request's worktree when one mentions it, else in the repository named like the Sentry project, with the exception, stack and tags in the prompt.

`[sentry]` in the config (also on the Settings screen) sets what is listed: `target` (`org/` for all of an organization's projects, `org/project` for one, empty for the one organization the CLI is signed in to), `query` in Sentry's search syntax (default `is:unresolved`) and `limit` (100). `enabled = false` turns the view off; without the CLI installed it says so. The palette finds issues by id or title, and "Go to Sentry" opens the view.

## Mail

Alt+8 shows your Outlook inbox, read over IMAP with your own sign-in. `kanso mail login` signs in once: it prints a Microsoft code to enter in the browser (the same sign-in Thunderbird uses, so it needs no app registered in your organization), keeps the refresh token in the system keyring and turns `[mail]` on; restart Kanso after. `kanso doctor` says whether it still works.

The list shows conversations, the newest first: replies are grouped with what they answer (by their headers, as Outlook does), unread ones have a dot and are bold, flagged ones a flag, with who wrote, how many messages and how long ago. Beside it is the selected conversation, the newest message first, with the quoted history cut from each reply and your own replies from Sent Items in between. A mail written in HTML shows as it reads: its links as their text (Ctrl-click opens them), its pictures drawn in terminals that show images (the ones the mail carries, and the ones it loads from the web unless `remote_images = false` under `[mail]`, since loading them tells the sender you read it); icons and tracking pixels are left out. `Enter` moves into it to scroll (and marks it read, as Outlook does), `Esc` back; on a narrow terminal it opens over the list. `x` archives the conversation (to `archive` under `[mail]`, else the server's archive folder), `u` marks it read or unread, `!` flags it or takes the flag off; each shows at once and goes back if the server refuses. `/` filters by sender, recipient or subject, `o` opens Outlook on the web, `r` lists again. The inbox is listed every two minutes (`mail_interval_secs` under `[sync]`) and cached between runs; the palette finds conversations by sender or subject.

The top row is the whole inbox: `Enter` or `c` there starts Claude on it with `inbox.md`, the newest conversations listed in the prompt, to say what needs you first and what can be archived. `c` on a conversation starts Claude on that one with `mail.md`, its thread in the prompt. Both run in Kanso's mail folder (`~/.local/share/kanso/mail`), whose `CLAUDE.md` explains the `kanso mail` commands, and which lets Claude list, search and read mail without asking; archiving, moving and marking ask first.

`kanso mail` works on its own too, for scripts and for Claude anywhere. Each command takes `--json`:

| Command | Does |
| --- | --- |
| `kanso mail list` / `search` | messages, newest first, in INBOX or `--folder`; `--from`, `--to`, `--subject`, `--text`, `--since`, `--before` (`YYYY-MM-DD`), `--unread`, `--flagged`, `--limit` |
| `kanso mail folders` | the folders, with their role (archive, sent, trash) |
| `kanso mail show <uid>` | one message with its text and attachment names |
| `kanso mail thread <uid>` | its conversation, from the folder and Sent Items, oldest first; `--full` keeps the quoted history |
| `kanso mail archive <uid>...` | archives messages; `move <folder> <uid>...` moves them |
| `kanso mail read`, `unread`, `flag`, `unflag <uid>...` | marks messages |
| `kanso mail skill` | installs the `kanso-mail` skill in `~/.claude/skills`, so Claude in any directory knows these commands; `--print` prints it. Once installed, Kanso brings it up to date each time it starts. To let Claude read mail anywhere without asking, allow the read commands in `~/.claude/settings.json`: `Bash(kanso mail list:*)`, `search`, `show`, `thread`, `folders` and `Bash(kanso outlook events:*)` |

A uid is a message's number within its folder (`--folder` for another than INBOX) and changes when the message moves.

## Claude Code sessions

Pressing `c` on a ticket:

1. picks the repo from `[[repos]]`: by its `match` rules, else the repo of the ticket's merge request, else a component or label named like a repo or one of its aliases, else a repo or alias named in the summary (`kestrel: fetch users`, `Rf: keep the customer`) or in its epic's; a picker, likely ones first, appears only when that leaves several or none,
2. creates or reuses a branch and worktree named after the ticket (`{key}-{slug}`), running any `post_worktree` commands,
3. writes the ticket, its merge requests' feedback and its latest comments to `~/.cache/kanso/sessions/<KEY>/<session id>.md` and passes it to Claude with `--append-system-prompt-file`,
4. starts `claude` on Kanso's own tmux server with a session id that Kanso remembers, so the next `c` can resume the same conversation, and shows it in the [Claude view](#the-claude-view).

`c` works on whatever is focused, in every view, and the first message Claude gets depends on it. Each kind has its own prompt file in `~/.config/kanso/prompts/`, written with Kanso's default on first start; edit them to change what Claude is asked. `{name}` variables are filled in, and `<!-- -->` comments (the defaults list their variables in one) are left out.

| Focused on | Prompt file | Claude is asked to |
| --- | --- | --- |
| a ticket (board or detail) | `ticket.md` | check the branch and propose a plan |
| your own merge request | `mr-feedback.md` | go through the open threads and failed jobs |
| someone else's merge request | `mr-review.md` | review the change, without editing code |
| a review thread on your merge request | `thread-feedback.md` | address that thread |
| a review thread on someone else's | `thread-review.md` | help you answer it |
| a failed job | `failed-job.md` | find out why it failed and fix it |
| an item on the Dashboard | as for its ticket or merge request | as above; a finished session opens in the Claude view |
| a whole item of the [daily summary](#dashboard) | `summary-item.md` | say where each ticket, merge request or mail it is about stands and what is needed from you, without changing or posting anything; always a new session |
| a Slack conversation or thread | `slack.md` | help you answer it; when it names a ticket or merge request Kanso knows, Claude works on that one |
| the whole inbox, the top row of the Mail view | `inbox.md` | go through the inbox and say what needs you first, then offer what can be archived; in Kanso's mail folder, where Claude reads and changes mail with `kanso mail` |
| a mail conversation | `mail.md` | summarise it and what is asked of you, with the thread in the prompt; then help with a reply (shown, never sent) |
| a notification in the history | as for its ticket or merge request | as above; `Enter` on a finished Claude session's opens it |
| a Sentry issue | `sentry.md` | find the cause in the code and propose a fix, without changing code yet; in the work of the ticket or merge request that mentions the issue |
| New chat, atop the Claude view | `chat.md` | nothing: empty by default, Claude waits for your first message |

Merge request work runs on the merge request's branch, with the merge request, its threads, its ticket and (for a failed job) the end of the job's log in Claude's context. Threads and failed jobs always start a new session; tickets and merge requests offer to resume the last one of the same kind. Each session keeps its own context file, so a review and a fix for a failed job of the same merge request do not mix.

`C` does the same but first opens the prompt, filled in, so you can add to it or change it for this one session; `Ctrl-d` empties it to write your own. Above it is the directory Claude starts in, filled with where the item's last session ran. Left as it is (or empty), Kanso picks it as `c` does. Changed (`Tab` to get there, `Tab` again completes a path), Claude starts in that directory as a new session, without a worktree. Between them, `Tab` on to Model and Effort and `←`/`→` pick one for this session (`--model`, `--effort`): both start at default, which leaves Claude's own (and any `--model` in `extra_args`) as it is. The models offered are `models` under `[claude]` (`fable`, `opus`, `sonnet` and `haiku` by default; Claude's aliases or full model names), the efforts are `low` to `max`.

`Ctrl-c` and `Ctrl-Shift-c` do what `c` and `C` do without going to the Claude view: Kanso still asks what it has to (resume or new, which repo), then prepares the worktree and starts Claude in the background while you go on where you are, so you can start several one after the other. In a Claude session `Ctrl-c` is Claude's, and in a popup or text field it closes or clears it. In the palette they are "Start Claude and stay here" and the same with the prompt to edit. To have `Ctrl-c` quit instead, set `quit = "ctrl-c"` under `[keys]`.

Most terminals use `Ctrl-Shift-c` to copy, so Kanso never sees it. Either give the action another key (`claude_edit_stay = "alt-c"` under `[keys]`), or free it in the terminal. Ghostty can keep copying while text is selected and pass the key on otherwise, with this in its config:

```
keybind = performable:ctrl+shift+c=copy_to_clipboard
```

### Chat

`a` opens a chat with Claude beside the board (on a ticket) or in the merge request panel, for questions without leaving Kanso: what does this ticket need, what does this reviewer mean, why does this job fail. It runs `claude -p` in plan mode in the same worktree and with the same context as `c`, so Claude can read the code but never changes files from here. Replies stream in, with the files Claude looked at.

The chat is the same Claude session as `c`: `Ctrl-o` closes the chat and continues the conversation in Claude Code, where Claude can make changes. `Esc` leaves the chat running in the background and `a` comes back to it; a chat whose session is running right now does not start, so two processes never share a session. Each reply is a full Claude request, priced like one in Claude Code.

### The Claude view

Alt+4 lists every Claude session Kanso started: the running ones, then the ones that ended in the last two weeks, newest first. Each says what it is doing (working on the ticket, reviewing the merge request, picking up review feedback, addressing or following up a review thread, fixing a failed pipeline job), which ticket or merge request it is about, and whether Claude is working or waiting for you.

The Claude tab in the title bar carries a live count, visible from every view: a braille spinner (animated while any session runs) with how many sessions are working, and a green dot with how many have finished a turn and wait for you. A session busy with a background agent or a permission prompt counts as working.

`Enter` (or `c`) opens the session in the view itself, between Kanso's title bar and status bar, with the list of sessions kept beside it as a sidebar and the open one highlighted there. Under each session's name the sidebar shows the model and effort it runs with (`opus 5.5 high`), as its transcript records them, so a model or effort changed in Claude (`/model`) shows too; the list shows them after the item's title. It is the real `claude`, and every key goes to it (including `Shift+Enter` and `Shift+Tab`, carried through with the kitty keyboard protocol) and the mouse wheel scrolls its history (`Ctrl`-click opens a link, a label or a bare address, in the browser), except `Ctrl-]`, which moves to the sidebar (so does `←` at the start of Claude's empty input, where Claude would open its agents view; with text typed it moves the cursor as usual), and `Alt+1` to `Alt+9`, which still switch views (the session stays open, and Alt+4 brings it back). In the sidebar, `Enter` opens another session in its place, `Ctrl-]` or `l` goes back to Claude and `Esc` closes the session, leaving the list over the whole view; the session keeps running. An ended session continues in the folder it worked in. `c` anywhere else starts or resumes Claude the same way and opens it here.

The sessions run on Kanso's own tmux server (`tmux -L kanso`), so they keep running when you switch views or quit Kanso, and are there again when it starts; tmux is needed for this, and `kanso doctor` checks it. Sessions started before the Claude view, in a window of your own tmux, are listed too: `Enter` switches your tmux to that window, and once such a session ends it continues in the Claude view.

New chat, the top row of the list, starts a fresh `claude` session with nothing asked yet. `Enter` (or `c`) starts one about nothing in particular, in a repo you pick (the one of the last such chat first, then the default ones), in the repo itself rather than a worktree. Below the repos, Directory takes any other folder to start it in, with `Tab` completing the path. Under that, as in `C`'s editor, `Tab` moves on to the model and the effort, picked with `←`/`→` (default leaves it to Claude); `Enter` starts it from any of them. `Shift+Enter` (from any row, and in the sidebar) first opens a search of the tickets and merge requests Kanso has: the chat then runs in the picked item's worktree with its ticket or merge request in Claude's context, as with `c`, but always as a new session. `C` on New chat opens `chat.md` for editing first. A session for a ticket is named by its key and title (`SHOP-150 Retry failed card payments`), and a review of someone else's merge request as the merge request reads in GitLab, its title then its number (`Round VAT per invoice !482`). A session renamed in Claude Code (`/rename`) takes that name in the list, for every session Kanso started.

Claude Code sessions you started yourself, in any terminal, are listed under "Not started by Kanso", folded to a title with how many there are; `Enter` on it unfolds them, with their folder, branch (and the ticket it names) and the terminal they run in. Background sessions (`claude --bg`) are listed under the name Claude gave them, and `Enter` opens one in the view, beside the list, through `claude attach`: leaving it (`Ctrl-z` there, or quitting `claude attach`) leaves it running in the background. A session running in a terminal of its own cannot be shown; Kanso says which terminal it is in. Set `other_claude_sessions` under `[ui]` (or on the Settings screen) to `open` to start unfolded, or `hidden` to leave them out.

`/` searches beyond the sessions listed: every Claude Code session on this PC, from its transcript in `~/.claude/projects`, shows under "Other sessions on this PC" while a query is typed or kept. Results come in tiers, the newest first within each: every word in the title or folder, then every word in one of your prompts, a merge request link or the session id, then (with deep search) every word somewhere in what Claude answered, then a fuzzy match on the title or folder for a typo. A match not in the title shows where it matched. `Ctrl-D` while typing turns deep search on or off; it looks through Claude's text replies, not tool calls or their output. `Enter` on a result opens it in the view: one that runs or ran in the background through `claude attach`, any other continued in the background first (`claude --bg --resume`, in the folder it ran in) and then attached. The transcripts are read when the Claude view shows, again after a minute, and what was read is cached (`claude-sessions.json` in Kanso's cache folder), so only changed transcripts are read again. `hidden` for `other_claude_sessions` leaves these out too.

`/` searches the sessions, in the list and in the sidebar beside an open one (`Ctrl-]` first to get there from Claude). Every word must appear in the session's name, its ticket or merge request and that item's title, its repo or branch, or the ticket or merge requests it is linked to, so `/SHOP-142` also finds the chats about the ticket's merge requests. While searching, the folded sections open and unfinished sessions older than two weeks show too, under "Older"; the cursor goes to the first match, `Enter` keeps the search and `Enter` again opens the session. The palette (`Ctrl+K`, or `@` to search sessions only) finds a session by its ticket's key as well.

`x` marks a session finished, in the list and in the sidebar. A running one asks first (`x` again) and is then stopped. Finished sessions are listed last, under "Finished", folded to a title like the sessions Kanso did not start, the latest finished first; they no longer count as "Claude is done" on the Dashboard, and `c` on their ticket or merge request starts a new session instead of offering to continue them. Their conversation is kept: `Enter` on a finished session continues it and takes it out of Finished, and `x` on one takes it out without starting it.

`s` on a ticket, a merge request or a Dashboard item opens its latest running session in the Claude view, with the keys going to Claude and every session listed beside it; without one running, the list has the keys and the cursor goes to its latest session. A ticket's sessions include those of its merge requests, and its `Enter` menu has the same. The open session is a highlighted bar in the sidebar, wherever the cursor is. `\` opens the session's ticket. Cards with a session show `◆`, highlighted while one runs.

`kanso context PROJ-123` prints the context document Claude gets.

If Kanso is ever killed in a way that leaves your terminal in a strange state, run `reset`.

## Doctor

`kanso doctor` checks everything Kanso depends on in one go: the config, signing in to Jira, GitLab, Slack, Sentry and mail, each repository (and which GitLab project it checks out), `git`, `claude` (including the flags Kanso uses), `tmux`, the notification daemon and the cache. Each line says what is wrong and what to do; it exits non-zero when something Kanso needs does not work.

## Notifications

While Kanso runs, it shows a desktop notification when something happens to your work: a pipeline of your merge request fails (urgent) or passes, someone approves it or opens new threads on it, someone asks for your review, assigns you a ticket or moves one of yours. Everything new on the Dashboard notifies too: a Claude session that finished, threads waiting for your reply, conflicts, a merge request ready to merge, a green draft, a teammate's merge request that needs approval and a ticket in progress without a merge request. Changes you make from Kanso itself are not news, and ignored tickets and merge requests (`i`) say nothing. Each notification is shown once, also across restarts, and the first sync after Kanso starts only sets the baseline, so starting it does not replay the day. Turn them off, or leave kinds out, on the Settings screen or under `[notifications]` in the config (see `config.example.toml`).

While Kanso's own window is the active one, nothing pops up on the desktop: what is not already in front of you shows in the status bar instead, and everything is in the [history](#notification-history). The sound still plays. (Started with `--here`, Kanso cannot tell which window is active and always shows them.)

Clicking a notification brings Kanso up (the window that shows it, or a new terminal, as the tray icon does) and goes where it is about: a merge request's to it in the Merge requests view, a ticket's to it on the board, a finished Claude session's to that session in the Claude view, a meeting reminder's to the meeting in the Calendar.

### Notification history

Alt+0 (the tab after Mail) lists every notification, also those held back from the desktop while Kanso was the active window, newest first, in a box per day: the time, what kind it is (urgent ones in red), its title and its text. Those that came since you last looked have a dot, and the tab counts them, except ones you already opened or put away on the desktop (a right click in Omarchy, or your desktop's dismiss): those are read. So is one about what you have in front of you, when it comes or once you go there: the merge request selected in the Merge requests view or on the Dashboard, the ticket selected on the Board or the Dashboard, the Claude session that is open, and every meeting reminder while the Calendar shows. While Kanso is hidden behind its tray icon nothing counts as in front of you. `Enter` on the top row, Mark all as read, marks the whole list; "Mark all notifications as read" in the palette (`Ctrl+K`) does it from any screen. The last 1000 are kept, across restarts. `Enter` goes where the notification is about, as clicking it does; the keys for merge requests and tickets work on its subject as everywhere else (`c`/`C` Claude, `O` the merge request, `A`, `R`, `v`, `y`/`Y`, `f`/`F`), and `/` filters on kind, title and text.

Each notification plays a sound: Kanso's `default` unless you pick another. Kanso comes with `default`, `pling`, `reverb` and `wooiewoo`. Your own are audio files (mp3, ogg, opus, wav or flac) in a `sounds/` folder beside the config file, picked by file name without the extension; one named like Kanso's replaces it. Any other file can be picked by its path. On the Settings screen, Sound under Notifications opens the list (each sound plays as the cursor reaches it, the last row takes a path with `Tab` completing it) and Volume goes from 0 to 100. `Enter` on a notification opens its own settings beside the list: whether it shows, whether it plays a sound (Play, `Enter` to turn it off and on again without losing the sound picked), its own sound (or `off`) and its own volume (`←`/`→` by 10), `x` going back to the ones for all and `p` showing it once with its sound. Test notification, under the notifications, shows one with the sound for all, so you see and hear one before saving. News told twice is shown once: a new review thread on your merge request is not followed by "Threads wait for your reply" for the same thread, nor an approval or a passed pipeline by "Ready to merge" or "Draft is green" (within 10 minutes). Several notifications at once play one sound. Kanso plays it with the first of `pw-play`, `paplay`, `mpv` or `ffplay` it finds; `kanso doctor` says which.

## Settings

Alt+9 (always, the last tab) shows the settings: Jira, GitLab, Sentry, Mail, your repositories, worktrees, Claude, sync intervals, notifications and the interface, each with what it does and its default. `Enter` changes the selected one (a toggle flips, a choice moves to the next option, the board is picked from the boards Jira lists, a sound from the list of sounds, a notification opens its own settings, the rest is typed in place), `x` puts it back to its default and `t` signs in to Jira and GitLab with what you entered, before saving. `s` saves the changes together; comments and anything else in the config file stay as they were. Tokens are typed as `env:NAME`, `cmd:COMMAND`, `keyring:ENTRY` or the token itself, which goes to the system keyring (into the file only when there is no keyring) and is never shown. What Kanso sets up at start (the sites, tokens, board, sync intervals and colors) applies after a restart, the rest right away. `u` drops unsaved changes; `q` does not quit while there are any.

Under Repositories, after GitLab, are the checkouts Claude works in (`[[repos]]` in the config), with the GitLab project each one checks out. `Enter` on a repository moves into its settings beside the list: its aliases (other names tickets use for it, such as `rf`), the Jira projects, components and labels whose tickets go to it, whether it is a default, its worktree strategy and the setup commands run in a new worktree. `Enter` types a list (comma-separated, the commands separated by `;`) or flips the others, `x` clears one and `Esc` goes back. While you type Jira projects, components or labels, what Jira has is listed below them, the ones on your board first, and narrowed down as you type: `↑`/`↓` pick one and `Tab` puts it in place of the word you are typing; `Enter` does the same for a word that is not one of them yet, and keeps the list once it is. Components come from the repository's Jira projects, or from the projects on your board when it has none. `Enter` on "Add a repository" types the path of another one (`Tab` completes it) and adds it once it is a git checkout not listed yet; `x` on a repository removes it from the config, after asking, and leaves the checkout itself alone. All of this is written right away, without `s`, and only the key changed is touched. Claude can start in a new repository at once; merge requests from its `origin` show after a restart.

Under Prompts, at the bottom, are the files Claude's first message is made from (`~/.config/kanso/prompts/`). `Enter` edits one in Kanso, `Ctrl-s` saves it and `Esc` leaves it as it was; `x`, or `Ctrl-r` while editing, starts from Kanso's own prompt. A saved prompt is used from the next `c` on.

Under Ignored, the last row, are the tickets and merge requests you set aside with `i`, newest first. `Enter` opens the list beside the settings: type to search it (on key, title, or "ticket" and "merge request"), `↑`/`↓` move, `Enter` brings the selected one back, and `Esc` closes it. Ignored items are kept in the cache database, so they stay ignored across restarts.

## Logs

Kanso writes a log to the file `kanso log` prints (`~/.local/state/kanso/kanso.log`). By default it has every error Kanso showed you, failed requests with what was asked for, changes made in Jira (moves, assignments), Claude sessions started and ended, and crashes. Start Kanso with `--debug` to also log every request to Jira and GitLab and how long it took, and follow along in another terminal with `tail -f "$(kanso log)"`. `KANSO_LOG` takes a full filter instead; `KANSO_LOG=kanso=trace` adds every HTTP call. `kanso context` and `kanso config check` print their warnings to stderr.

## Releasing

Write the release's notes first, for people rather than as a list of commits, in `docs/releases/v0.2.0.md` (`##` headings; see the earlier ones) and commit them. Without that file the notes fall back to the commits since the previous tag.

`tools/release.sh 0.2.0` releases from a clean `main`: it sets the version in `Cargo.toml` and `Cargo.lock`, writes `CHANGELOG.md` (every release's notes, from `tools/changelog.sh`), commits that as "Release 0.2.0", tags `v0.2.0` and pushes both.

`release.yml` checks that the tag matches `Cargo.toml`, runs CI and builds the x86_64 Linux binary. It then builds both AUR packages as an AUR user would: `kanso-tui-bin` from that binary, and `kanso-tui-git` from the tagged commit with the tests in `check()`. It publishes a GitHub release with the binary, its SHA-256 checksum and the release's notes (`tools/release-notes.sh`), with `CHANGELOG.md` attached. Last, it pushes both PKGBUILDs from `packaging/aur` (version and checksum pinned by `tools/aur.sh`) and their `.SRCINFO` to the AUR, using the `AUR_SSH_PRIVATE_KEY` repository secret.

## License

MIT, see [LICENSE](LICENSE).
