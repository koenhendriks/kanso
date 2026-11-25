# Kanso

A fast, keyboard-driven terminal cockpit that puts your Jira tickets, their GitLab merge requests and Claude Code sessions on one Kanban board.

Built with Rust, ratatui, crossterm and tokio. See [docs/PLAN.md](docs/PLAN.md) for the architecture and milestone plan.

## Status

- Milestone 1, read-only Jira board with local cache: done
- Milestone 2, Claude Code launcher with git worktrees: done
- Next: GitLab merge requests, ticket transitions, settings screen, notifications

## Getting started

```sh
cargo install --path . --root ~/.local
kanso
```

On first start Kanso asks for what it needs: your Jira site, email and an [API token](https://id.atlassian.com/manage-profile/security/api-tokens) (stored in the config file, read from a command such as `pass show jira`, or taken from an environment variable), then lets you pick your board from a list, asks for your team (on sprint boards) and optionally adds a repository. Answers go to `~/.config/kanso/config.toml` (mode 600); later starts skip straight to the board, and the setup only returns for settings that are missing or no longer work. If no repository is configured when you press `c`, Kanso asks for one then.

`config.example.toml` documents every option for hand editing. `kanso config check` tests the config without starting the TUI.

The board is cached in `~/.cache/kanso/cache.sqlite`, so later starts show it immediately and refresh in the background. Logs go to `~/.local/state/kanso/kanso.log` (`KANSO_LOG=kanso=debug` for more).

## Onboarding

The first start walks through everything Kanso needs. Each step is saved as soon as it succeeds.

**1. Connect to Jira.** Your site (`yourcompany`, the domain, or a pasted board URL all work), email and API token. The token can live in the config file, come from a command such as `pass show jira`, or from an environment variable. Kanso tests the login before saving anything.

![Connect to Jira](docs/images/onboarding-1-connect.png)

**2. Pick your board.** Every board your account can see, filterable by name, project key or id.

![Pick your board](docs/images/onboarding-2-board.png)

**3. Your team (optional).** On sprint boards, the active sprints are listed and the ones matching your team are marked as you type. Skipped for kanban boards. A further step then picks the team's backlog sprint, preselecting "<team> Backlog".

![Your team](docs/images/onboarding-3-team.png)

**4. Add a repository (optional).** The checkout Kanso creates worktrees in when you press `c`. Tab completes paths; leave it empty to skip and Kanso asks again the first time you need it.

![Add a repository](docs/images/onboarding-4-repo.png)

## Teams and sprints

When several teams share a board, their sprint names usually say which team they belong to ("Otter Sprint 42", "Birch Sprint 42"). Set `team = "otter"` under `[jira]` (the setup asks for it) and Kanso shows the active sprints whose name contains your team. `S` switches to all active sprints and back. If no active sprint matches, the board shows every sprint and the status bar says so.

Each team also keeps an inactive sprint as its backlog ("Otter Backlog"). Its tickets appear in a lane at the bottom of the board, below the unassigned tickets. Kanso looks for "<team> Backlog" by default; set `backlog_sprint` under `[jira]` for a different name, or `""` to hide the lane. The setup offers the board's inactive sprints to pick from.

The Unassigned and Backlog lanes fold away with `u` and `b`; Kanso remembers which ones you folded.

## Colors

On [Omarchy](https://omarchy.org) Kanso uses the active theme's palette and follows theme switches while it runs. Elsewhere it uses your terminal's colors, so it matches whatever terminal theme you have. Set `theme = "terminal"` under `[ui]` to always use the terminal's colors.

## Keys

| Key | Action |
|---|---|
| `Alt+1` / `Alt+2` | switch view: Board / Merge requests (shown as tabs in the title bar) |
| `h j k l` / arrows | move between columns and cards |
| `g` / `G`, `Ctrl-d` / `Ctrl-u` | first / last card, half page |
| `Enter` | open ticket detail (`Esc` / `q` to go back) |
| `p` | toggle preview pane |
| `m` | cycle Mine + unassigned / Mine / All |
| `S` | toggle your team's sprint / all active sprints |
| `u` / `b` | fold or unfold the Unassigned / Backlog lane |
| `r` | refresh now |
| `c` | open the ticket in Claude Code (resume or start a new session if one exists) |
| `w` | create or reuse the ticket's worktree without starting Claude |
| `o` | open the ticket in the browser |
| `q`, `Ctrl-c` | quit |

## Claude Code sessions

Pressing `c` on a ticket:

1. picks the repo from `[[repos]]` (by Jira project, component or label; a picker appears when several match),
2. creates or reuses a branch and worktree named after the ticket (`{key}-{slug}`), running any `post_worktree` commands,
3. writes the ticket to `~/.cache/kanso/sessions/<KEY>/context.md` and passes it to Claude with `--append-system-prompt-file`,
4. starts `claude` with a session id that Kanso remembers, so the next `c` can resume the same conversation.

Inside tmux, Claude opens in a new tmux window (or split, see `claude.launcher`) and Kanso stays on screen; pressing `c` again switches to that window. Outside tmux, Kanso hands the terminal to Claude and comes back when Claude exits. Cards with a session show `◆`, highlighted while its tmux window is open.

`kanso context PROJ-123` prints the context document Claude gets.

If Kanso is ever killed in a way that leaves your terminal in a strange state, run `reset`.
