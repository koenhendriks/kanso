# Outlook in Kanso: plan

Your Microsoft 365 Outlook calendar as a view of its own (Alt+7), so meetings sit beside your tickets and merge requests. This first effort is the calendar (read plus RSVP); Outlook email is a later, separate one. Built the way the rest of Kanso is: an `outlook/` client over Microsoft Graph, `domain` types, `Cmd`s for every call, a view with its own pane enum, and the keys through the keymap (see `AGENTS.md`). The one real divergence is auth: Graph needs OAuth with refreshable tokens, where Jira, GitLab and Slack each use a single static credential.

## Auth: device code flow

`kanso outlook login` runs the OAuth 2.0 device code flow (RFC 8628): it prints a URL and a short code, you sign in to Microsoft in a browser, and Kanso polls until you authorize. No app registration is needed: it reuses the "Microsoft Graph Command Line Tools" public client (`14d82eec-204b-4c2f-b7e8-296a70dab67e`), a Microsoft first-party app preauthorized for delegated Graph scopes over device code. (The Azure CLI client id `04b07795-...` is not preauthorized for Graph and fails with `AADSTS65002`.) Both client id and tenant are overridable in `[outlook]`.

- Scope: `https://graph.microsoft.com/Calendars.ReadWrite offline_access openid profile` (read plus RSVP, a refresh token, and the id claims the doctor check reads).
- Tenant: configurable, default `organizations` (work and school accounts). Device code is not supported under `common`.
- The refresh token is the only persisted credential, stored in the system keyring as `outlook-refresh`. The access token lives only in memory; the client refreshes it when it is within 60s of expiry. Microsoft rotates refresh tokens, so a rotated one is written back to the keyring.
- A dead refresh token (`invalid_grant`) surfaces as `OutlookError::SignedOut` ("run `kanso outlook login`"), mirroring Slack's `SignedOut`. Re-running `kanso outlook login` re-authorizes.

If the tenant blocks device code flow or third-party use of the CLI client id via Conditional Access, the fallback is a registered Entra app: same code, a different `client_id` in `[outlook]`.

## The code

- `outlook/auth.rs`: the device code flow and token refresh, hand-rolled over `reqwest` (the token endpoints are two form POSTs, so no OAuth SDK). `device_start`, `device_poll` (treats `authorization_pending`/`slow_down` as keep-waiting), `refresh`.
- `outlook/client.rs`: `OutlookClient` holds the refresh token in an `Arc<Mutex<TokenCache>>` plus the client id, tenant and base URL. `access_token()` refreshes on demand; every Graph call does `.bearer_auth(...)`. Central `check()` maps 401/403 to `SignedOut`, 429 to `RateLimited`, else `Http`.
- `outlook/dto.rs`: the OAuth and Graph wire types.
- `outlook/mod.rs`: the `client(&OutlookConfig)` factory, `me()`, and `device_login()`.
- `[outlook]` config in `config/model.rs`; keyring entry in `config/secret.rs`; `check_outlook` in `doctor.rs`; `kanso outlook login` in `cli.rs`/`main.rs`.

## Milestones

- **O0 Auth plumbing** (done): auth + client token layer, `[outlook]` config, keyring, `kanso outlook login`, `check_outlook`. Proves the device-code risk before any UI.
- **O1 Read-only week view**: `fetch_events` (`/me/calendarView`), domain types, state, `outlook_view` + `ui/outlook`, shell wiring, a dedicated slow poll loop, cache, demo data, snapshot. "This week" agenda grouped by day, previous/next week navigation. Claude (`c`) opts out.
- **O2 Event detail**: attendees, location, body and join link pane; `o` opens in Outlook web, `J` joins the online meeting.
- **O3 RSVP**: `respond` write path (accept/decline/tentative), the Respond pane, optimistic UI confirmed or reverted by the result.
- **Later**: Outlook email view; a dashboard "next meeting" and notifications.
