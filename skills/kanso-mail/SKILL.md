---
name: kanso-mail
description: Read, search, triage, archive and flag the user's Outlook mail with `kanso mail`, and read their calendar and accept or decline meetings with `kanso outlook`. Use when asked about their email or inbox, what needs attention, mail from or to someone, a mail thread, archiving, moving, flagging or marking mail read, their meetings or agenda, or answering an invitation.
---

# Outlook mail and calendar through `kanso`

Kanso reads the user's Outlook mailbox over IMAP with their own sign-in. Every
command below works without Kanso running. Always pass `--json` and read the
JSON; never guess at mail you have not listed or shown.

## Finding mail

```bash
kanso mail list --json                       # newest 50 in INBOX
kanso mail list --limit 200 --json           # more
kanso mail list --unread --json
kanso mail search --from mila --json         # sender name or address contains
kanso mail search --to ops@ --since 2026-12-01 --json
kanso mail search --subject invoice --before 2026-12-15 --json
kanso mail search --text "credit note" --json   # headers or text
kanso mail list --folder Archive --json      # another folder
kanso mail folders --json                    # folder names and roles
```

Every filter given must match. Each message in the JSON has:

- `uid`: its number **within its folder**; commands take it with `--folder` when
  the folder is not INBOX. It changes when the message moves, so list again after
  moving mail.
- `conversation`: the same for every message of one conversation. Group by it to
  see threads; the newest message of a conversation is its state.
- `subject`, `from` / `to` / `cc` (`name`, `email`), `date` (UTC), `seen`,
  `flagged`, `answered` (the user replied), `attachments` (a guess from the
  content type).

## Reading

```bash
kanso mail show 1234 --json                  # one message with its text
kanso mail thread 1234 --json                # the whole conversation, oldest first,
                                             # with the user's replies from Sent
kanso mail thread 1234 --full --json         # keep each message's quoted history
```

`thread` drops the history each reply quotes, so every message appears once.
Read the thread, not one message, before judging a conversation. Reading does
not mark anything read.

Every command signs in to the mailbox again, and Exchange refuses sign-ins when
too many come at once. To read many messages, run `show` or `thread` one at a
time in a loop, never in parallel (no `xargs -P`, no background jobs), and pick
from the `list` output what is worth opening first.

## Changing mail

```bash
kanso mail archive 1234 1240 1241            # move to the archive folder
kanso mail move 1234 --to "Projects/Storefront"
kanso mail read 1234 1240                    # mark read
kanso mail unread 1234
kanso mail flag 1234
kanso mail unflag 1234
```

Add `--folder NAME` when the messages are not in INBOX. Several uids go in one
command. These change the user's real mailbox: before archiving, moving or
marking more than a handful of messages, list what you are about to change
(sender, subject, date) and ask the user to confirm, unless they already told
you exactly what to do. Never archive or move a conversation the user has not
answered when it asks them something, unless they say so.

## Triage

To say what needs attention, list the unread and recent mail, group it by
`conversation`, and read the threads that might matter. Rank what needs the
user: a direct question or request to them, a deadline, a customer or
manager waiting, something broken. Put newsletters, notifications and mail
where they are only in cc last, and offer to archive those. Name each item by
sender, subject and date, and give its uid so the user (or you) can act on it.

## Calendar

```bash
kanso outlook events --json                  # this week's meetings
kanso outlook events --week 2026-12-21 --weeks 2 --json
kanso outlook events --full --json           # with each description
kanso outlook respond ID accept              # or tentative, decline
kanso outlook respond ID decline --note "On leave that day"
kanso outlook respond ID accept --series     # every occurrence of a series
```

Each meeting has `id` (what `respond` takes), `subject`, `start` and `end`
(with their time zone), `organizer`, `my_response` (`accepted`, `tentative`,
`declined`, `not answered`, `organizer`), `can_respond`, `recurring`, and
`attendees` with each one's `response`. Find the meeting by subject and day
before answering, and say which one you mean. Answering mails the organizer:
do it only when the user asked to answer that meeting. Declining removes the
meeting from the calendar. Without `--series` an answer is for that one
occurrence. When the calendar comes from a published feed instead of
Exchange, `id` is null and meetings cannot be answered.

## When it fails

`Mail: signed out; run kanso mail login` means the sign-in expired: tell the
user to run `kanso mail login`; do not try to sign in yourself. The calendar
uses the same sign-in.

`IMAP refused the sign-in: ... User is authenticated but not connected` means
too many connections, not an expired sign-in: do not ask the user to sign in
again. Wait 10 seconds and retry that one message, a few times if needed, then
go on one at a time. The error goes to stderr and stdout stays empty, so when
saving to files check the exit code or for empty files, and fetch those again
before judging the mail. If it keeps failing after a minute or two, stop and
tell the user.
