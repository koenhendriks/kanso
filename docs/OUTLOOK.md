# Outlook in Kanso: plan

Your Microsoft 365 Outlook calendar as a view of its own (Alt+6), so meetings sit beside your tickets and merge requests. This first effort is a read-only "this week" calendar; RSVP and email are later, separate efforts. Built the way the rest of Kanso is: an `outlook/` module, `domain` types, a `Cmd` per fetch, a view with its own pane enum, and the keys through the keymap (see `AGENTS.md`).

## Backend: a published iCalendar feed

Kanso reads the calendar from a published `.ics` feed URL, not over Microsoft Graph. This was a deliberate choice after Graph's OAuth path was blocked: the company's tenant requires admin consent for any app to read calendars (device code with the Azure CLI client failed with `AADSTS65002`; the Graph CLI client hit an "admin approval required" screen). A published feed needs no app, no OAuth and no admin consent, just the secret feed URL.

The Graph OAuth plumbing that was built first (device code flow, token client, `kanso outlook login`) lives in git history (commits `39969d5`, `95de65a`) in case an admin ever consents Graph and RSVP becomes worth adding.

### What the feed gives, and does not

A published Outlook feed is your own calendar as `VEVENT`s. It carries: subject, start/end (with a Windows `TZID` and a `VTIMEZONE`), location, description (the Teams join link is embedded in it), `STATUS`, all-day flag, `X-MICROSOFT-CDO-BUSYSTATUS` (busy/free/tentative/oof), and recurrence (`RRULE` + `EXDATE`, with single occurrences overridden by separate `RECURRENCE-ID` events).

It does **not** carry attendees, the organizer, or your per-event response status, and it cannot be written to. So the view is read-only (no RSVP), the detail pane has no attendee response marks, and `X-MICROSOFT-CDO-BUSYSTATUS` stands in for the response (tentative, out of office). Published feeds also lag: a change can take a while to appear.

## The code

- `outlook/ics.rs`: pure parsing and recurrence expansion. Unfolds the folded lines, parses `VEVENT`s, and expands recurrence **bounded to the week being shown** (so it stays cheap): for each date in the window it tests the `RRULE` (`FREQ` WEEKLY/MONTHLY/DAILY with `INTERVAL`, `BYDAY`, `UNTIL`, `WKST`), applies `EXDATE`s, and lets `RECURRENCE-ID` overrides replace the generated occurrence. Date math is over a day-number (days since 1970-01-01, Howard Hinnant's algorithm) so it does not lean on one calendar-crate API; only the final local-to-instant resolution goes through `jiff`, so DST is correct. A small Windows-to-IANA time-zone map covers the common zones, with the system zone as fallback.
- `outlook/mod.rs`: `OutlookClient` (a `reqwest` client plus the secret feed URL), `fetch_text`, `fetch_events(window, tz)`, `event_count` (for the doctor), and the `client(&OutlookConfig)` factory.
- `domain/outlook.rs`: `CalendarEvent`, `ShowAs`, and grouping/formatting (`group_by_day`, `time_range`).
- `[outlook]` config `{ enabled, ics_url }` in `config/model.rs`; the `outlook-ics` keyring entry in `config/secret.rs`; `check_outlook` in `doctor.rs`; `kanso outlook login [url]` (stores the feed URL after checking it fetches) and `kanso outlook events` (prints this week, to check parsing) in `cli.rs`/`main.rs`.

## Milestones

- **O0 ICS backend** (done): fetch + parse + recurrence expansion, `[outlook]` config, keyring, `kanso outlook login`, `kanso outlook events`, `check_outlook`. Verified against the real feed: this week's events parse, recurrence expands, the doctor is green.
- **O1 Read-only week view** (done): `app/outlook_view.rs` (rows, `act`, `shown`, `event`, selection by event id), `ui/outlook.rs`, all shell wiring (Alt+6, before Settings as the last view; `Focus::Outlook`, `Cmd::OutlookFetch`, `OutlookEvent`), a slow poll tick (`sync.outlook_interval_secs`, default 120s), demo data and a snapshot. "This week" agenda grouped by day, with `H`/`L` for the previous/next week and `t` for this week; `/` filters by subject and location. Claude (`c`) opts out.
- **Cache** (done): weeks are kept in `OutlookOn::weeks` by their Monday, so a revisited week shows at once and refreshes behind it when older than two minutes; the current week is also saved to the SQLite cache (`outlook.week`, `Cmd::SaveOutlookWeek`) and loaded at start, so the view opens without waiting on the feed. A late answer for a week no longer shown is kept, not dropped.
- **O2 Event detail** (done): `OutlookPane::Event`, beside the agenda from 110 columns, over it below: subject, time, location, busy/free, cancelled, the Teams join link, and the description through the shared `markdown_body`. The feed's description is plain text, so `ics::description_markdown` keeps its lines as hard breaks, escapes Markdown characters and drops Outlook's Teams block (between its rules of underscores; `J` joins instead). `o` opens the day in Outlook on the web (the feed has no per-event link), `J` joins the online meeting. No attendee list (not in the feed).
- **Next meeting and reminders** (done): `domain::outlook::upcoming` (the meeting under way, else the next today) drives a line over the Dashboard, where `J` joins it; `reminders` turns meetings starting within `[outlook] remind_minutes` (default 5) into `EventKind::Meeting` notifications on each `OutlookEvent::Minute`, kept once per run in `OutlookOn::reminded` and once across runs by the notification store. The poll now fetches the current week from the start, whatever the view shows. `Cmd::JoinMeeting` opens a Teams link as `msteams://…` when `xdg-mime` names a handler for `msteams:` (Teams for Linux registers one; it turns the link back into the same https one), else in the browser. Out-of-office, all-day and cancelled events are not meetings for either.
- **O3 Week grid** (next): the week as Outlook on the web shows it, a column per day (Monday to Friday, the weekend when it has meetings) with the hours down the side and each meeting a block spanning its time, overlapping meetings side by side in their column, all-day events in a row over the grid and the present as a red line across today. A toggle beside the agenda (both stay: the agenda reads better on a narrow terminal), `h`/`l` across days and `j`/`k` through a day's meetings, scrolled to the working hours, `Enter` opening the same detail.
- **Later**: RSVP (needs Graph + admin consent); Outlook email.
