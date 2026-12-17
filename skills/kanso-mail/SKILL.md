---
name: kanso-mail
description: Read, search, triage, archive and flag the user's Outlook mail with the `kanso mail` command. Use when asked about their email or inbox, what needs attention, mail from or to someone, a mail thread, or to archive, move, flag or mark mail read.
---

# Outlook mail through `kanso mail`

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

## When it fails

`Mail: signed out; run kanso mail login` means the sign-in expired: tell the
user to run `kanso mail login`; do not try to sign in yourself.
