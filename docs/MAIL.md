# Mail in Kanso

The Outlook inbox as a view of its own (Alt+8), and Claude on the whole inbox or one conversation. Claude reads and changes mail through `kanso mail`, a command line over the same client, so it can search by person, read threads and archive in bulk without Kanso running.

## Backend: IMAP with OAuth, as Thunderbird does

Microsoft Graph needs an app that the tenant's admin consents to, which is what blocked the calendar (see `OUTLOOK.md`). IMAP on `outlook.office365.com:993` takes an OAuth token too (XOAUTH2), and Thunderbird's public client id is already consented in most tenants, since organizations allow Thunderbird. Kanso signs in with that client id and the device code flow: `kanso mail login` prints a code, the user enters it at microsoft.com/devicelogin, and Kanso gets an access token for `IMAP.AccessAsUser.All` plus a refresh token. The refresh token goes to the keyring (`mail-refresh`); Microsoft rotates it on each refresh, and the new one is written back. A refresh refused with `invalid_grant` or `interaction_required` becomes `MailError::SignedOut`, which says to run `kanso mail login` again. `tenant` and `client_id` under `[mail]` can point at another app when an organization blocks Thunderbird.

Reading never marks mail read: headers are fetched with `BODY.PEEK[HEADER.FIELDS (...)]` and bodies with `BODY.PEEK[]`. Each command opens its own connection (about a second against Exchange), which keeps the client simple and the view's poll far apart (two minutes).

## Conversations

IMAP has no threads. `domain::mail::group` links messages that share a Message-ID, In-Reply-To or References entry, or Outlook's Thread-Index (its first 22 bytes are the conversation's), with a union-find; Outlook's own conversations come out the same. A thread is fetched by searching the folder and Sent Items for the subject without its reply marks, then grouping the results and keeping the selected message's group, so the user's own replies are in it.

`strip_quoted` cuts the history a reply quotes (an underscore rule, `-----Original Message-----`, "On ... wrote:", Outlook's From/Sent header block, also in Dutch, and `>` lines), so a thread reads as its messages, in the view and in Claude's prompt. `kanso mail thread --full` keeps it.

## HTML

A message's HTML part is kept beside its text (`MailBody::html`, not cached or sent to Claude, who gets the text with its links written out). `ui::mail_body` lays it out with `html2text`'s rich renderer, one table cell per row (mail lays out with tables, and a picture in a column beside text would otherwise cut the text up), then joins a short label cell ending in `:`, or a diff's line number, to the value under it. Links are drawn as their text and made OSC 8 links over the cells after the frame is drawn; pictures go through `thread::draw_images` like every other body. Pictures the message carries (`cid:`) are decoded from its parts; others are fetched with a plain client, no cookies or sign-in, at most 40 per conversation, unless `remote_images` is off. Pictures declared or found 32 pixels or smaller (icons, spacers, tracking pixels) are neither fetched nor drawn.

## Claude

`c` in the Mail view starts Claude in `~/.local/share/kanso/mail`, written at start by `mail::workspace::prepare`: its `CLAUDE.md` is the `kanso-mail` skill without its front matter, and `.claude/settings.json` allows the read commands (`list`, `search`, `show`, `thread`, `folders`) so Claude reads without asking, while archive, move and marking still ask. On the inbox row the prompt (`inbox.md`) carries a line per conversation (the newest message's uid, when, from whom, subject, unread count); on a conversation (`mail.md`) it carries the stripped thread. `kanso mail skill` installs the same instructions as a skill in `~/.claude/skills`, for Claude started anywhere else; an installed one is rewritten at Kanso's start when it differs from this version's (`mail::cli::refresh_skill`), and one not installed is left out.

## Not yet

- Sending or replying: Claude drafts a reply in the session, the user sends it from Outlook. IMAP cannot send; SMTP with the same token could.
- Folders other than the inbox in the view (the CLI reads any folder).
- Attachments are named, not opened.
