pub mod edit;
mod model;
mod secret;
pub mod settings;

use std::path::{Path, PathBuf};

pub use edit::{ConfigDoc, Missing};
pub use model::*;
pub use secret::{
    GITLAB_KEYRING_ENTRY, JIRA_KEYRING_ENTRY, MAIL_REFRESH_KEYRING_ENTRY,
    OUTLOOK_ICS_KEYRING_ENTRY, SLACK_COOKIE_KEYRING_ENTRY, SLACK_TOKEN_KEYRING_ENTRY, SecretSource,
    store_in_keyring,
};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("no config file at {0}; copy config.example.toml there to get started")]
    Missing(PathBuf),
    #[error("could not read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config in {path}: {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error("{0}")]
    Invalid(String),
    #[error("secret: {0}")]
    Secret(String),
}

pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(ConfigError::Missing(path.to_owned()));
        }
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    let config: Config = toml::from_str(&text).map_err(|source| ConfigError::Parse {
        path: path.to_owned(),
        source: Box::new(source),
    })?;
    validate(&config)?;
    Ok(config)
}

pub(crate) fn validate(config: &Config) -> Result<(), ConfigError> {
    let host = &config.jira.host;
    if !(host.starts_with("https://") || host.starts_with("http://")) {
        return Err(ConfigError::Invalid(format!(
            "jira.host must start with https:// (got {host:?})"
        )));
    }
    if config.sync.gitlab_interval_secs < 5 || config.sync.gitlab_active_interval_secs < 5 {
        return Err(ConfigError::Invalid(
            "sync.gitlab intervals must be at least 5 seconds".into(),
        ));
    }
    let gitlab_host = config.gitlab.host.trim();
    if !gitlab_host.is_empty()
        && !(gitlab_host.starts_with("https://") || gitlab_host.starts_with("http://"))
    {
        return Err(ConfigError::Invalid(format!(
            "gitlab.host must start with https:// (got {gitlab_host:?})"
        )));
    }
    if config.sync.jira_interval_secs < 10 {
        return Err(ConfigError::Invalid(
            "sync.jira_interval_secs must be at least 10".into(),
        ));
    }
    let notifications = &config.notifications;
    if std::iter::once(&notifications.volume)
        .chain(notifications.volumes.values())
        .any(|volume| *volume > 100)
    {
        return Err(ConfigError::Invalid(
            "notifications volumes go from 0 to 100".into(),
        ));
    }
    if config.sync.sentry_interval_secs < 60 {
        return Err(ConfigError::Invalid(
            "sync.sentry_interval_secs must be at least 60".into(),
        ));
    }
    if config.sync.mail_interval_secs < 30 {
        return Err(ConfigError::Invalid(
            "sync.mail_interval_secs must be at least 30".into(),
        ));
    }
    if config.sync.outlook_interval_secs < 30 {
        return Err(ConfigError::Invalid(
            "sync.outlook_interval_secs must be at least 30".into(),
        ));
    }
    let mut names = std::collections::HashSet::new();
    for repo in &config.repos {
        if !names.insert(repo.name.as_str()) {
            return Err(ConfigError::Invalid(format!(
                "repo name {:?} is used more than once",
                repo.name
            )));
        }
    }
    crate::app::keymap::Keymap::new(&config.keys).map_err(ConfigError::Invalid)?;
    if !config.worktree.branch_template.contains("{key}") {
        return Err(ConfigError::Invalid(
            "worktree.branch_template must contain {key}, otherwise branches cannot be linked back to tickets".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_parses() {
        let config: Config = toml::from_str(include_str!("../../config.example.toml")).unwrap();
        validate(&config).unwrap();
        assert_eq!(config.sync.jira_interval_secs, 60);
        assert_eq!(config.repos[0].matches.components, ["API"]);
        assert_eq!(
            config.notifications.events,
            crate::domain::notify::EventKind::ALL,
            "the example lists every kind"
        );
        use crate::domain::notify::EventKind;
        let notifications = &config.notifications;
        assert_eq!(notifications.sound(EventKind::Meeting), ("pling", 100));
        assert_eq!(notifications.sound(EventKind::ClaudeDone), ("off", 100));
        assert_eq!(
            notifications.sound(EventKind::PipelineFailed),
            ("default", 80)
        );
    }

    #[test]
    fn backlog_sprint_defaults_to_team_backlog() {
        let mut config: Config = toml::from_str(include_str!("../../config.example.toml")).unwrap();
        config.jira.team = Some("otter".into());
        assert_eq!(
            config.jira.backlog_sprint().as_deref(),
            Some("otter Backlog")
        );
        config.jira.backlog_sprint = Some("Otter Icebox".into());
        assert_eq!(
            config.jira.backlog_sprint().as_deref(),
            Some("Otter Icebox")
        );
        config.jira.backlog_sprint = Some(" ".into());
        assert_eq!(config.jira.backlog_sprint(), None);
        config.jira.team = None;
        config.jira.backlog_sprint = None;
        assert_eq!(config.jira.backlog_sprint(), None);
    }

    #[test]
    fn expands_tilde_paths() {
        let home = directories::BaseDirs::new().unwrap().home_dir().to_owned();
        assert_eq!(expand_tilde("~/Code/api"), home.join("Code/api"));
        assert_eq!(expand_tilde("/srv/api"), PathBuf::from("/srv/api"));
    }

    #[test]
    fn minimal_config_gets_defaults() {
        let config: Config = toml::from_str(
            r#"
            [jira]
            host = "https://example.atlassian.net"
            email = "me@example.com"
            token = { env = "X" }
            board_id = 1
            "#,
        )
        .unwrap();
        assert!(config.jira.only_active_sprint);
        assert_eq!(config.jira.done_days, 14);
        assert_eq!(config.ui.default_scope, ScopeConfig::MineUnassigned);
    }

    #[test]
    fn keys_must_name_an_action_and_a_key() {
        let mut config: Config = toml::from_str(include_str!("../../config.example.toml")).unwrap();
        config.keys.insert("refresh".into(), "F5".into());
        validate(&config).unwrap();
        config.keys.insert("refresh".into(), "hyper-r".into());
        assert!(validate(&config).is_err());
        config.keys.clear();
        config.keys.insert("reload".into(), "R".into());
        assert!(validate(&config).is_err());
    }

    #[test]
    fn rejects_host_without_scheme() {
        let mut config: Config = toml::from_str(include_str!("../../config.example.toml")).unwrap();
        config.jira.host = "example.atlassian.net".into();
        assert!(validate(&config).is_err());
    }
}
