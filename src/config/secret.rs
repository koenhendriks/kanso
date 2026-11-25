use std::process::Command;

use secrecy::SecretString;
use serde::Deserialize;

use super::ConfigError;

#[derive(Clone, Deserialize)]
#[serde(untagged)]
pub enum SecretSource {
    Env { env: String },
    Cmd { cmd: String },
    Plain(String),
}

impl std::fmt::Debug for SecretSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Env { env } => f.debug_struct("Env").field("env", env).finish(),
            Self::Cmd { cmd } => f.debug_struct("Cmd").field("cmd", cmd).finish(),
            Self::Plain(_) => f.write_str("Plain(<redacted>)"),
        }
    }
}

impl SecretSource {
    pub fn resolve(&self) -> Result<SecretString, ConfigError> {
        let value = match self {
            Self::Plain(value) => value.clone(),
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
