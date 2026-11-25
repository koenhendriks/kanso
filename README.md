# Kanso

A fast, keyboard-driven terminal cockpit that puts your Jira tickets, their GitLab merge requests and Claude Code sessions on one Kanban board.

Built with Rust, ratatui, crossterm and tokio. See [docs/PLAN.md](docs/PLAN.md) for the architecture and milestone plan.

## Status

Milestone 1 (read-only Jira board with local cache) is in place. GitLab, Claude Code launching and the settings screen follow in later milestones.

## Getting started

```sh
cargo install --path .
mkdir -p ~/.config/kanso
cp config.example.toml ~/.config/kanso/config.toml
$EDITOR ~/.config/kanso/config.toml        # Jira host, email, board id
export KANSO_JIRA_TOKEN=...                # https://id.atlassian.com/manage-profile/security/api-tokens
kanso config check                         # validates config and tests the Jira connection
kanso
```

The board is cached in `~/.cache/kanso/cache.sqlite`, so later starts show it immediately and refresh in the background. Logs go to `~/.local/state/kanso/kanso.log` (`KANSO_LOG=kanso=debug` for more).

## Keys

| Key | Action |
|---|---|
| `h j k l` / arrows | move between columns and cards |
| `g` / `G`, `Ctrl-d` / `Ctrl-u` | first / last card, half page |
| `Enter` | open ticket detail (`Esc` / `q` to go back) |
| `p` | toggle preview pane |
| `m` | toggle Mine / All |
| `r` | refresh now |
| `q`, `Ctrl-c` | quit |

If Kanso is ever killed in a way that leaves your terminal in a strange state, run `reset`.
