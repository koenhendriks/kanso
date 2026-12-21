use std::path::PathBuf;

use color_eyre::eyre::{Result, eyre};
use directories::ProjectDirs;

pub struct Paths {
    pub config: PathBuf,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl Paths {
    pub fn resolve(config_override: Option<PathBuf>) -> Result<Self> {
        let dirs = ProjectDirs::from("", "", "kanso")
            .ok_or_else(|| eyre!("could not determine the home directory"))?;
        let cache_dir = dirs.cache_dir().to_owned();
        let state_dir = dirs
            .state_dir()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| cache_dir.clone());
        Ok(Self {
            config: config_override.unwrap_or_else(|| dirs.config_dir().join("config.toml")),
            cache_dir,
            state_dir,
        })
    }

    pub fn cache_db(&self) -> PathBuf {
        self.cache_dir.join("cache.sqlite")
    }

    /// Files handed to Claude, one per session, e.g. `sessions/KAN-1/<session id>.md`.
    pub fn sessions_dir(&self) -> PathBuf {
        self.cache_dir.join("sessions")
    }

    /// Config of the tmux server Claude sessions run on (`tmux -L kanso`).
    /// What the Claude view's search read from every transcript on this PC.
    pub fn claude_index(&self) -> PathBuf {
        self.cache_dir.join("claude-sessions.json")
    }

    pub fn tmux_config(&self) -> PathBuf {
        self.cache_dir.join("tmux.conf")
    }

    pub fn log_file(&self) -> PathBuf {
        self.state_dir.join("kanso.log")
    }

    pub fn create_dirs(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.cache_dir)?;
        std::fs::create_dir_all(&self.state_dir)
    }
}

/// Shell-style tab completion of a directory path as typed by the user.
/// Completes to the longest common prefix of matching directories; a unique
/// match gets a trailing slash. Hidden directories only match a leading dot.
pub fn complete_dir(input: &str) -> Option<String> {
    complete(input, true)
}

/// As `complete_dir`, with files too; a unique file gets no slash.
pub fn complete_path(input: &str) -> Option<String> {
    complete(input, false)
}

fn complete(input: &str, dirs_only: bool) -> Option<String> {
    let (head, tail) = match input.rfind('/') {
        Some(at) => input.split_at(at + 1),
        None if input == "~" => return Some("~/".into()),
        None => ("", input),
    };
    let dir = if head.is_empty() {
        PathBuf::from(".")
    } else {
        crate::config::expand_tilde(head)
    };
    let mut matches: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| !dirs_only || e.path().is_dir())
        .filter_map(|e| {
            let dir = e.path().is_dir();
            Some((e.file_name().into_string().ok()?, dir))
        })
        .filter(|(name, _)| {
            name.starts_with(tail) && (tail.starts_with('.') || !name.starts_with('.'))
        })
        .map(|(name, dir)| if dir { format!("{name}/") } else { name })
        .collect();
    matches.sort();
    if let [only] = matches.as_slice() {
        return Some(format!("{head}{only}"));
    }
    // A shared prefix stops before a directory's slash.
    let names: Vec<&str> = matches.iter().map(|m| m.trim_end_matches('/')).collect();
    let mut common = *names.first()?;
    for name in &names[1..] {
        while !name.starts_with(common) {
            let cut = common.char_indices().last().map_or(0, |(i, _)| i);
            common = &common[..cut];
        }
    }
    Some(format!("{head}{common}"))
}

/// The expanded path if it is a git checkout, otherwise a message for the user.
pub fn check_repo_dir(input: &str) -> Result<PathBuf, String> {
    let path = crate::config::expand_tilde(input.trim().trim_end_matches('/'));
    if !path.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    if !path.join(".git").exists() {
        return Err(format!("{} is not a git repository", path.display()));
    }
    Ok(path)
}

/// The directory name, made unique among `existing`.
pub fn repo_name(path: &std::path::Path, existing: &[String]) -> String {
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let mut name = base.clone();
    let mut n = 2;
    while existing.contains(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn completes_directories() {
        let tmp = TempDir::new().unwrap();
        for dir in ["kanso", "kanban", "other", ".hidden"] {
            std::fs::create_dir(tmp.path().join(dir)).unwrap();
        }
        std::fs::write(tmp.path().join("kfile"), "").unwrap();
        let root = format!("{}/", tmp.path().display());

        assert_eq!(
            complete_dir(&format!("{root}k")),
            Some(format!("{root}kan"))
        );
        assert_eq!(
            complete_dir(&format!("{root}kans")),
            Some(format!("{root}kanso/"))
        );
        assert_eq!(
            complete_dir(&format!("{root}.h")),
            Some(format!("{root}.hidden/"))
        );
        assert_eq!(complete_dir(&format!("{root}zzz")), None);

        // With files: a unique file gets no slash, the prefix stops short of
        // the directories'.
        assert_eq!(
            complete_path(&format!("{root}kf")),
            Some(format!("{root}kfile"))
        );
        assert_eq!(complete_path(&format!("{root}k")), Some(format!("{root}k")));
    }

    #[test]
    fn checks_repo_dirs_and_names() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("api");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        assert_eq!(
            check_repo_dir(&format!("{}/", repo.display())),
            Ok(repo.clone())
        );
        assert!(
            check_repo_dir(&tmp.path().display().to_string())
                .unwrap_err()
                .contains("not a git repository")
        );
        assert_eq!(repo_name(&repo, &["api".into(), "api-2".into()]), "api-3");
    }
}
