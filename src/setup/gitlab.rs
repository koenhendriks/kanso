//! The GitLab step of the setup: site and token, tested before saving.

use std::process::{Command, Stdio};

use tui_input::Input;

use super::Storage;
use crate::config::{SecretSource, expand_tilde};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitlabField {
    Host,
    Storage,
    Secret,
}

pub const GITLAB_FIELDS: [GitlabField; 3] =
    [GitlabField::Host, GitlabField::Storage, GitlabField::Secret];

pub struct GitlabForm {
    pub host: Input,
    pub storage: Storage,
    pub secret: Input,
    pub focus: GitlabField,
    pub error: Option<String>,
    /// glab is installed, so its stored token is the default.
    pub has_glab: bool,
}

impl GitlabForm {
    pub fn new(host: String, has_glab: bool) -> Self {
        Self {
            host: Input::new(host),
            storage: if has_glab {
                Storage::Command
            } else {
                Storage::Config
            },
            secret: Input::default(),
            focus: GitlabField::Host,
            error: None,
            has_glab,
        }
    }

    /// `glab config get token --host <host>`, used when the command field is
    /// left empty: glab already holds a token for most GitLab users.
    pub fn default_command(&self) -> Option<String> {
        let host = host_name(self.host.value())?;
        self.has_glab
            .then(|| format!("glab config get token --host {host}"))
    }

    pub fn secret_source(&self) -> Option<SecretSource> {
        let value = self.secret.value().trim().to_owned();
        match self.storage {
            Storage::Command if value.is_empty() => {
                self.default_command().map(|cmd| SecretSource::Cmd { cmd })
            }
            _ if value.is_empty() => None,
            Storage::Config => Some(SecretSource::Plain(value)),
            Storage::Keyring => Some(SecretSource::Keyring {
                keyring: super::GITLAB_KEYRING_ENTRY.to_owned(),
            }),
            Storage::Command => Some(SecretSource::Cmd { cmd: value }),
            Storage::Env => Some(SecretSource::Env { env: value }),
        }
    }
}

/// `https://git.example.com` from `git.example.com`, a URL, or a pasted
/// merge request link.
pub fn normalize_host(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let with_scheme = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    let url = reqwest::Url::parse(&with_scheme).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

fn host_name(input: &str) -> Option<String> {
    let normalized = normalize_host(input)?;
    reqwest::Url::parse(&normalized)
        .ok()?
        .host_str()
        .map(str::to_owned)
}

/// The GitLab host most likely meant: the one behind the `origin` remote
/// of the first configured repo that has one.
pub fn guess_host(repo_paths: &[String]) -> Option<String> {
    repo_paths.iter().find_map(|path| {
        let output = Command::new("git")
            .arg("-C")
            .arg(expand_tilde(path))
            .args(["remote", "get-url", "origin"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        remote_host(String::from_utf8_lossy(&output.stdout).trim())
    })
}

fn remote_host(remote: &str) -> Option<String> {
    let host = match remote.split_once("://") {
        Some((_, rest)) => {
            let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
            rest.split(['/', ':']).next()?
        }
        None => remote.split_once(':')?.0.rsplit('@').next()?,
    };
    (!host.is_empty() && host != "github.com").then(|| format!("https://{host}"))
}

pub fn glab_installed() -> bool {
    Command::new("glab")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_from_remotes_and_input() {
        assert_eq!(
            remote_host("git@git.example.com:group/app.git").as_deref(),
            Some("https://git.example.com")
        );
        assert_eq!(
            remote_host("https://git.example.com/group/app.git").as_deref(),
            Some("https://git.example.com")
        );
        assert_eq!(remote_host("git@github.com:me/app.git"), None);
        assert_eq!(
            normalize_host("git.example.com/group/app/-/merge_requests/3").as_deref(),
            Some("https://git.example.com")
        );
    }

    #[test]
    fn empty_command_falls_back_to_glab() {
        let form = GitlabForm::new("https://git.example.com".into(), true);
        assert!(matches!(
            form.secret_source(),
            Some(SecretSource::Cmd { cmd }) if cmd == "glab config get token --host git.example.com"
        ));
        let mut without_glab = GitlabForm::new("https://git.example.com".into(), false);
        assert!(without_glab.secret_source().is_none());
        without_glab.secret = Input::new("glpat-x".into());
        assert!(matches!(
            without_glab.secret_source(),
            Some(SecretSource::Plain(_))
        ));
    }
}
