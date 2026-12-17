use std::process::Command;

use secrecy::SecretString;
use serde::Deserialize;

use super::ConfigError;

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub enum SecretSource {
    Env {
        env: String,
    },
    Cmd {
        cmd: String,
    },
    /// An entry `kanso` / `keyring` in the system keyring: the Secret
    /// Service (GNOME Keyring, KWallet) on Linux, the Keychain on macOS.
    Keyring {
        keyring: String,
    },
    Plain(String),
}

/// The keyring service Kanso's secrets are stored under.
const KEYRING_SERVICE: &str = "kanso";

/// The keyring entries of the tokens typed into the setup or the settings.
pub const JIRA_KEYRING_ENTRY: &str = "jira-token";
pub const GITLAB_KEYRING_ENTRY: &str = "gitlab-token";
pub const SLACK_TOKEN_KEYRING_ENTRY: &str = "slack-token";
pub const SLACK_COOKIE_KEYRING_ENTRY: &str = "slack-cookie";
/// The published Outlook calendar feed URL, a secret since it grants read
/// access to the calendar.
pub const OUTLOOK_ICS_KEYRING_ENTRY: &str = "outlook-ics";
/// The OAuth refresh token for Outlook mail; Microsoft hands out a new one
/// on each refresh, which replaces it.
pub const MAIL_REFRESH_KEYRING_ENTRY: &str = "mail-refresh";

impl std::fmt::Debug for SecretSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Env { env } => f.debug_struct("Env").field("env", env).finish(),
            Self::Cmd { cmd } => f.debug_struct("Cmd").field("cmd", cmd).finish(),
            Self::Keyring { keyring } => {
                f.debug_struct("Keyring").field("keyring", keyring).finish()
            }
            Self::Plain(_) => f.write_str("Plain(<redacted>)"),
        }
    }
}

/// Stores `secret` in the system keyring as `name`, for a
/// `{ keyring = name }` source.
pub fn store_in_keyring(name: &str, secret: &str) -> Result<(), ConfigError> {
    keyring::Entry::new(KEYRING_SERVICE, name)
        .and_then(|entry| entry.set_password(secret.trim()))
        .map_err(|e| ConfigError::Secret(format!("could not store {name} in the keyring: {e}")))
}

impl SecretSource {
    pub fn resolve(&self) -> Result<SecretString, ConfigError> {
        let value = match self {
            Self::Plain(value) => value.clone(),
            Self::Keyring { keyring } => keyring::Entry::new(KEYRING_SERVICE, keyring)
                .and_then(|entry| entry.get_password())
                .map_err(|e| match e {
                    keyring::Error::NoEntry => ConfigError::Secret(format!(
                        "no {keyring} in the keyring; run the setup again or store it with kanso"
                    )),
                    e => ConfigError::Secret(format!("reading {keyring} from the keyring: {e}")),
                })?,
            Self::Env { env } => std::env::var(env).map_err(|_| {
                ConfigError::Secret(format!("environment variable {env} is not set"))
            })?,
            Self::Cmd { cmd } => {
                let output = Command::new("sh")
                    .args(["-c", cmd])
                    .output()
                    .map_err(|e| ConfigError::Secret(format!("could not run `{cmd}`: {e}")))?;
                if !output.status.success() {
                    return Err(ConfigError::Secret(format!(
                        "`{cmd}` exited with {}",
                        output.status
                    )));
                }
                String::from_utf8(output.stdout)
                    .map_err(|_| ConfigError::Secret(format!("`{cmd}` printed non-UTF-8 output")))?
            }
        };

        let value = value.trim();
        if value.is_empty() {
            return Err(ConfigError::Secret("secret is empty".into()));
        }
        Ok(SecretString::from(value.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use secrecy::ExposeSecret;

    use super::*;

    fn parse(toml_value: &str) -> SecretSource {
        #[derive(Deserialize)]
        struct Wrapper {
            token: SecretSource,
        }
        toml::from_str::<Wrapper>(&format!("token = {toml_value}"))
            .unwrap()
            .token
    }

    #[test]
    fn plain_string_resolves_trimmed() {
        let secret = parse(r#""  abc  ""#).resolve().unwrap();
        assert_eq!(secret.expose_secret(), "abc");
    }

    #[test]
    fn keyring_sources_parse_and_never_show_the_secret() {
        let source = parse(r#"{ keyring = "jira-token" }"#);
        assert!(matches!(&source, SecretSource::Keyring { keyring } if keyring == "jira-token"));
        assert_eq!(
            format!("{source:?}"),
            r#"Keyring { keyring: "jira-token" }"#
        );
    }

    /// Talks to the real system keyring: `cargo test -- --ignored keyring`.
    #[test]
    #[ignore = "uses the system keyring"]
    fn keyring_round_trip() {
        let name = "kanso-test-entry";
        store_in_keyring(name, "  s3cret  ").unwrap();
        let read = SecretSource::Keyring {
            keyring: name.into(),
        }
        .resolve()
        .unwrap();
        assert_eq!(read.expose_secret(), "s3cret");
        keyring::Entry::new(KEYRING_SERVICE, name)
            .unwrap()
            .delete_credential()
            .unwrap();
        let gone = SecretSource::Keyring {
            keyring: name.into(),
        }
        .resolve();
        assert!(gone.is_err_and(|e| e.to_string().contains("no kanso-test-entry")));
    }

    #[test]
    fn cmd_source_uses_stdout() {
        let secret = parse(r#"{ cmd = "printf 'from-cmd\n'" }"#)
            .resolve()
            .unwrap();
        assert_eq!(secret.expose_secret(), "from-cmd");
    }

    #[test]
    fn missing_env_var_is_reported_by_name() {
        let err = parse(r#"{ env = "KANSO_TEST_DOES_NOT_EXIST" }"#)
            .resolve()
            .unwrap_err();
        assert!(err.to_string().contains("KANSO_TEST_DOES_NOT_EXIST"));
    }

    #[test]
    fn debug_never_prints_plain_secret() {
        assert!(!format!("{:?}", parse(r#""hunter2""#)).contains("hunter2"));
    }
}
