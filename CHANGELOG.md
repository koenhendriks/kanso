# Changelog

What changed in each release (`tools/changelog.sh`): its notes in `docs/releases`, or the commits between the release tags.

## 0.13.0 (2026-12-30)

### Highlights

#### Start Claude and stay where you are

`c` and `C` take you to the Claude view. `Alt-c` and `Alt-Shift-c` start Claude on the same thing, but leave you on the view you are on.

- The worktree is prepared and Claude started in the background, so you can go on working, or start several one after the other. The status bar says when each one runs, or why it could not start.
- Kanso still asks what it has to: resume or start a new session, and which repo. `Alt-Shift-c` opens the prompt for editing first, as `C` does.
- They also work in a ticket's menu, a Slack message's menu and the palette, where they are "Start Claude and stay here" and the same with the prompt to edit.
- To move them to other keys, set `claude_stay` and `claude_edit_stay` under `[keys]`.

#### Larger text fields edit like a text editor

This goes for the prompt of `C`, prompt files, comments, replies, ticket descriptions and Slack messages.

- `Shift` with the arrows, `Home` or `End` selects. Typing, pasting or deleting then replaces or removes the selection.
- `Ctrl` with `←`/`→` moves by word, and with `Shift` selects by word. `Ctrl-Backspace` and `Ctrl-Delete` delete a word.
- `Ctrl-Home` and `Ctrl-End` go to the start and end of the text.

### Other changes

- Claude is done on the Dashboard has a row and a notification for each finished session, by the name it has in Claude Code (also after `/rename`). Several finished chats used to share one row that opened only the first.
- A ticket's Claude session is named by the ticket's key and title.
- `y` copies links as rich text again after Kanso was updated while it was running.
- The `kanso-mail` skill tells Claude to read one message at a time, and how to recognise that Exchange refused a sign-in because several commands ran at once.

## 0.12.0 (2026-12-28)

### Highlights

#### Start Claude on a whole item of the daily summary

An item in the Dashboard's summary is often about several things, like three merge requests to review together. `c` now starts one Claude session on all of it.

- `Tab` selects the first item as a whole, and `↑`/`↓` move between items. `→` goes to one of its tickets, merge requests or mails, where the keys work as before, and `←` back to the whole item.
- Claude gets everything the item is about, with links, branches and where each repository is on your PC. It starts in the worktree of the first merge request or ticket and says where each part stands, what is needed from you and in which order.
- What it is asked is a prompt file of its own, `summary-item.md`.
- The command palette finds the items by their title.

On an item about several things, keys such as `A`, `R` and `y` wait until you pick one with `→`.

#### Notifications that know what you are looking at

- While Kanso is the active window, nothing pops up on the desktop. What is not in front of you shows in the status bar, the sound still plays, and everything is in the Notifications view.
- A notification about what you have in view (the selected merge request or ticket, the open Claude session, a meeting while the Calendar shows) is marked read by itself.
- "Mark all as read" is the top row of the Notifications view, and in the palette from any screen.

### Other changes

- The daily summary knows whose turn a review thread is. It no longer tells you to resolve threads you already answered: those wait on the reviewer. The new rule in `prompts/daily.md` is only written when you have no such file yet, so with an existing one add it yourself, or remove the file and restart Kanso to get the new default.
- `Ctrl`-click opens a link inside a Claude session, whether it is a label or a bare address.

## 0.11.0 (2026-12-28)

### Highlights

#### Look at a colleague's calendar

`p` in the Calendar shows a colleague's calendar in place of yours, for as long as you look at it.

- Type a name or email address. People from your meetings show at once, the rest of your organization's directory after a short pause, and one misspelled name of two still finds them.
- Everything moves as in your own calendar: days, weeks, the grid or the agenda, and the filter.
- `J` joins an online meeting, whether you are invited or not. `x` answers a meeting that is in your calendar too: your own invitation, never theirs.
- `Esc`, or going to another view, brings your own calendar back as you left it. Nothing of theirs is kept.
- How much you see is up to them. A calendar not shared with you shows only when they are busy, and a private meeting stays private.

This needs the calendar over Exchange (`kanso mail login`), not a published feed. It is in the command palette too, as "Look at a colleague's calendar".

### Other changes

- The tray icon shows when Kanso starts at login before the panel does. Kanso asked for it once and then had none for as long as it ran; it now waits for a panel, and comes back when one restarts.
- `q` hides Kanso behind the tray icon only while a panel shows it, and quits otherwise.
- A notification put away on the desktop (a right click in Omarchy) or clicked open is marked read in the Notifications view. One the desktop holds back itself, as with do not disturb, stays unread.

## 0.10.1 (2026-12-21)

### Changes

- The `kanso-mail` skill for Claude Code stays up to date. Once installed with `kanso mail skill`, Kanso rewrites it each time it starts when it differs from the one this version ships, so Claude always knows the mail and calendar commands your `kanso` has. A skill you never installed is left alone.
- The README shows how to let Claude read your mail anywhere without asking: allow `Bash(kanso mail list:*)`, `search`, `show`, `thread`, `folders` and `Bash(kanso outlook events:*)` in `~/.claude/settings.json`. Archiving, moving, flagging and answering invitations keep asking.

## 0.10.0 (2026-12-21)

### Highlights

#### Search every Claude session on this PC

The Claude view's `/` search now looks beyond the sessions Kanso started. While you type, every Claude Code session on this PC, read from its transcript, can show under **Other sessions on this PC**.

- Results are ranked the way you would look for them, newest first within each step: every word in the title or folder, then in one of your prompts, a merge request link or the session id, then in what Claude answered, then a fuzzy match on the title for a typo.
- A match that is not in the title shows where it matched, so you can tell the right session from the others.
- **Deep search** also looks through Claude's replies (not tool calls or their output). Turn it on or off with `Ctrl-D` while typing; the status bar shows which it is.
- `Enter` opens the session in the view. One that runs or ran in the background is attached to. Any other is continued in the background first, in the folder it ran in, then attached, so it keeps running when you leave it.
- The transcripts are read when the Claude view opens and cached, so only the ones that changed are read again: a fraction of a second the first time, instant after that.

#### A daily summary that knows your mail

- The summary now weighs the mail in your inbox, read or not: a mail that asks you to do something stays on the list until you archive it, and Claude sees the start of each mail's text. Notification mail from GitLab and Jira is left to their own sections.
- Each item is labelled with the kind of work it is (`review`, `mr`, `dev`, `jira`, `mail`, `slack`, `meeting`, `other`) in a colored column beside its priority.
- A mail sender named in an item can be selected like a ticket or merge request: `Enter` opens their mail in the Mail view and `c` starts Claude on it.

### Fixes

- Background Claude sessions not started by Kanso open again. Claude Code 2.1.351 no longer accepts the full session id in `claude attach`, so opening one closed at once with "Left …; it keeps running in the background". Kanso now attaches with the short id.

## 0.9.0 (2026-12-18)

### Highlights

#### Notification history

A new Notifications view, the tab after Mail, keeps every notification Kanso showed. With every view on it is `Alt+0`, and Settings stays `Alt+9`.

- The newest come first, in a box per day: the time, what kind it is (urgent ones in red), its title and its text.
- Notifications that came since you last looked have a dot, and the tab counts them.
- The last 1000 are kept, also across restarts. The history starts with this version; notifications from before were not recorded.
- `Enter` goes where the notification is about: a merge request in the Merge requests view, a ticket on the board, a finished Claude session in the Claude view, a meeting reminder to the meeting in the Calendar.
- The keys for merge requests and tickets work on the notification's subject as everywhere else: `c`/`C` (Claude), `O`, `A`, `R`, `v`, `y`/`Y`, `f`/`F`. `/` filters on kind, title and text.

#### Click a notification to go there

Clicking a desktop notification brings Kanso up (the window that shows it, or a new terminal, as the tray icon does) and goes to what it is about, as `Enter` does in the history.

### Other changes

- Comments, descriptions, review threads and Slack messages draw links as their label alone, without the address after it; the label is still a link you can Ctrl-click in the terminal.
- Quotes get a bar down every row, also when a quote wraps.
- Ticket links Jira shows as cards (a pasted ticket URL) appear as the ticket's key.

## 0.8.0 (2026-12-18)

### Highlights

#### A daily summary on the Dashboard

The Dashboard now opens with what to focus on today. Claude writes it once a day from what Kanso already knows: your tickets, your merge requests and reviews, unread Slack direct messages and mentions, unread and flagged mail, and today's meetings. It gives a headline for the day, then the work in order of importance, each item with a priority (HIGH, MED, LOW), why it matters and the tickets and merge requests it is about. After that come the meetings still ahead with what to prepare, and what can wait.

- It is written about a minute after Kanso starts and Jira has synced, never before 05:00, and kept for the day, also across restarts.
- `S` writes it again, `z` folds it to a single line.
- `Tab` selects the tickets and merge requests it names. Move with the arrow keys: up and down between items, left and right along an item's references. Then use the Dashboard's keys as on any item: `Enter` opens a merge request beside the list or a ticket in its detail, and `c` (Claude), `O`, `y`, `A`, `R`, `v`, `f` and the palette work too.
- It runs `claude -p` with your own Claude Code sign-in, without tools, MCP servers or your settings, so it stays small (a few thousand tokens, about half a minute).
- Settings has a new Daily summary section: turn it on or off, and pick the model (`opus` by default) and effort (`medium`). What Claude is asked is the prompt file `prompts/daily.md`, editable from Settings.

#### Start at login, behind the tray icon

- **Start at login** (Settings, Interface) adds an autostart entry, so Kanso is already running when you sit down. The board has synced and the daily summary is written by the time you open it.
- **Start in the tray** (on by default) keeps it out of sight until `kanso` or a click on the tray icon shows it. Turn it off to open Kanso in a terminal at login instead.
- `q` now closes the terminal and leaves Kanso running behind its tray icon, so notifications keep coming. Quit Kanso in the tray menu or the palette quits it. `quit_to_tray = false` brings the old `q` back.

#### Back and forward

- `Alt+←` and `Alt+→` go back to where you were and forward again, as in a browser: every view, ticket, merge request, Claude session, Slack conversation, meeting, Sentry issue or mail thread you open is a step.
- `kanso back` and `kanso forward` do the same from outside, so the desktop can bind your mouse's back and forward buttons to them. The README shows how on Hyprland.

#### Calendar

- The Outlook view is now called Calendar.
- `Enter` on a meeting opens a menu: open its details, accept, accept tentatively or decline (this meeting or the whole series), answer with a note, join, open in the browser or copy the link.
- The same actions are in the command palette (`Ctrl+K`), where meetings can also be searched.

### Other changes

- Settings is always `Alt+9`, whichever views are on.
- Slack, Calendar, Sentry and Mail disappear completely while turned off: no tab, no `Alt` number, no hints or palette commands. The other tabs keep counting from 1. Turning one off in Settings takes effect at once.

## 0.7.0 (2026-12-17)

- Show mail in HTML with its links and pictures
- Read the calendar over Exchange, and answer invitations with x
- Add a Mail view, and Claude on the inbox or a conversation
- Search the Claude sessions beside an open one, and find old chats

## 0.6.0 (2026-12-15)

- Resolve, archive and share Sentry issues, and show them on their work
- Add a Sentry view
- Draw the tray icon's k smoothly at panel sizes
- Add a tray icon to bring Kanso up, restart or quit it
- Turn a notification's sound off and on
- Show news once when two sources tell it

## 0.5.1 (2026-12-15)

- Give the lane with the cursor its room, and show what a lane hides

## 0.5.0 (2026-12-15)

- Keep GitLab queries under the complexity limit
- Comment on Jira tickets, and try a notification from the settings
- Play a sound with notifications, picked per notification

## 0.4.0 (2026-12-14)

- Pick the model and effort when opening a chat in a repo
- Type a directory to open a new chat in
- Open the palette with Ctrl+K from a Claude session
- Go back to the sidebar with left at the start of Claude's input

## 0.3.0 (2026-12-14)

- Show each Claude session's model and effort in the Claude view
- Focus the window that shows Kanso instead of taking it over
- Pick the model and effort in C's editor

## 0.2.0 (2026-12-11)

- Release with one command and keep a changelog of every release
- Add a screenshot of the Outlook week grid to the README
- Find a merge request by its project's own name in the palette
- Show the Outlook week as a grid of days and hours

## 0.1.0 (2026-12-11)

- Release from tags on GitHub and publish to the AUR
- Retake the onboarding screenshots on made-up data
- Add the MIT license
- Keep Settings the last view: Outlook is Alt+6, Settings Alt+7
- Find a merge request by its bare number in the palette
- Name the next meeting on the Dashboard, remind of it, join in Teams
- Box the meeting under way instead of drawing a line under it
- Mark the present moment in the Outlook week
- Cache the Outlook week and open a meeting's detail
- Show the Outlook calendar as a read-only week view
- Read the Outlook calendar from a published ICS feed
- Sign in with the Graph CLI client, not the Azure CLI id
- Add Outlook auth plumbing: device code sign-in and the Graph token layer
- Name a review's Claude session after the merge request's title
- A directory field in C's prompt editor, and Ctrl-d to clear it
- A message box under every Slack conversation and thread
- Slack message menu, edit and delete, a box on the selection, and Slack in Ctrl+K
- Day and New lines between Slack messages
- A Recent section under Unread in the Slack list
- Slack images open full size, like on merge requests
- Unread on top of the Slack list, and u to mark unread
- o in the Slack view opens the desktop app, not the browser
- Groups of my own in the Slack list, and group messages apart
- Read and answer Slack in Kanso: the Slack view at Alt+5
- Send tickets and merge requests to Slack with f and F
- Slack plan: use the session of my own Slack login
- Slack plan: no app install, post as me, full view, f and F to send
- Plan Slack: send tickets and merge requests, and a Slack view
- Take the suggestion the arrows chose on enter, also with nothing typed
- Pick a repo's Jira projects, components and labels from what Jira has
- Give repos aliases, and set every repo setting on the Settings screen
- Open a ticket in the repo it names, without asking
- Add and remove repositories on the Settings screen
- Document dev-panel link resilience and focus-gated mouse
- Keep dev-panel links when one project denies access
- Render every Markdown body through one shared helper
- Render images in a ticket's description
- Capture the mouse only while a Claude session is focused
- Show live session counts on the Claude tab
- Show thread replies in the panel, indented, and name who replied
- Count only the author's reply as answering requested changes
- Wrap the copied link's HTML so Slack keeps the title
- Do not call a busy Claude session done on the dashboard
- Show a ticket Claude is working on as in progress on the dashboard
- Name a Claude session as it is named in Claude Code
- Start a new Claude chat from the top of the Claude view
- Document the subsystems and a code map for a fresh session
- Make Shift+Enter and the mouse wheel reach the embedded Claude
- Give a review verdict with v, and list requested changes as Waiting for update
- Carry Shift+Enter (and Shift+Tab) into the embedded Claude
- Add yourself as a reviewer with R, beside assign with A
- Assign a merge request to yourself with A, everywhere
- Offer the ticket's link wherever a ticket is in view
- O and y work on the merge request in view, everywhere
- Copy a merge request's link as rich text with y
- Go from a Claude session to its merge request with O
- Open background Claude sessions started outside Kanso in the Claude view
- Filter every list with /, not only the board
- Make web addresses and Markdown links Ctrl-clickable
- Scroll a long description in the merge request panel with j/k
- Run one Kanso at a time, in a tmux session of its own
- Document the command palette and show it in the demo
- Create Jira tickets from the palette
- Search all of Jira and GitLab from the palette
- Create Jira tickets through the client
- Add a Ctrl+K command palette
- Search all of Jira and GitLab merge requests
- Give Claude the keys when s opens a session
- Open an item's session with s instead of filtering the Claude view
- Finish Claude sessions with x in the Claude view
- Keep the Claude sessions beside an open session
- List Claude sessions Kanso did not start in the Claude view
- Show Claude sessions in a Claude view inside Kanso
- Ignore tickets and merge requests with i
- Show the settings screen in kanso demo
- Add screenshots of the dashboard, board, ticket and merge requests to the README
- Add kanso demo with made-up tickets and merge requests
- Box the sections of the dashboard, merge requests and settings
- Group the dashboard's merge requests by project with p
- Reply to and resolve a review thread from where it is open
- Show images in review threads, and name them in previews
- Leave a line after a dashboard entry with several reasons
- Open a merge request's panel on the dashboard itself
- Put a merge request's reasons together on the dashboard
- Copy a ticket's link or its parent's from the menu
- Open on a dashboard of what needs me
- Fold the ticket detail's sections like the merge request panel
- Show the board per person and fold lanes from their titles
- Edit a prompt beside the settings list when there is room
- Take a backlog ticket into the sprint from its menu
- Show teammates' merge requests short of approvals, edit prompts in Kanso
- Turn off LTO in the PKGBUILD and mark milestone 5 done
- Package Kanso for Arch and build releases in CI
- Let keys be moved and draw in plain ASCII
- Keep the first key when the terminal ignores the image query
- Add a settings screen
- Keep tokens in the system keyring
- Show every key with ? and suspend with Ctrl-z
- Add kanso doctor
- Notify about my pipelines, reviews and tickets on the desktop
- Stop showing what chat replies cost
- Drop late answers for an older version of what was asked
- Chat with Claude about a ticket or merge request inside Kanso
- Show a ticket's Jira comments in its detail and give them to Claude
- Filter the board with /
- Move a ticket one column with H and L
- Log what Kanso does everywhere it was silent
- Log every request, and make the log easy to find
- Load the details of merged merge requests from unwatched projects
- Show the keys of the screen the user is on
- Keep the ticket detail's state in one place
- Give the Merge requests view and the ticket detail their own panes
- Keep the Merge requests view on the same merge request across syncs
- Show the images of merge request descriptions
- Keep the latest merge on top of Recently merged
- Start Claude for whatever is focused, with editable prompt files
- Open a merge request's ticket also when the board does not show it
- Keep the MR panel's indent on wrapped rows and theme Markdown headings
- Fold the MR panel's description and threads, jump to them with d and t
- Prefer the branch's ticket over description mentions when linking
- Open failed job logs from the side panel and ticket view
- Always show the shortcuts at the bottom of the board
- Link merge requests to tickets their description mentions
- Focus the MR side panel on Enter, show MR descriptions, open tickets beside the board
- Style code blocks and navigate threads from the ticket view
- Color the project headers in the Merge requests view
- Render Markdown in opened review threads
- Group the Merge requests view by project with p
- Add Assign to me / Unassign me to the ticket menu
- Add Recently merged to the Merge requests view
- Navigate into review threads and read their replies
- List merge requests I approved under Approved by me
- Stop crashing when the terminal closes under Kanso
- Show merge requests in the Merge requests view instead of the browser
- Add an action menu on tickets with status moves
- M3: GitLab merge requests on the board
- Draw a border line under the title bar
- Add a title bar with switchable views
- Show the team's backlog sprint in a foldable lane
- Show unassigned tickets in a lane below my own
- Add onboarding section with setup screenshots to the README
- Filter the board on the team's active sprints
- Use the active Omarchy theme's colors
- Accept pasted text in input fields
- Ask for missing configuration on startup
- M2: launch Claude Code per ticket in its own worktree
- M1: read-only Jira board with local cache
- Add architecture and implementation plan
