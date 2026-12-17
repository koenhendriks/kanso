//! The folder Claude works on mail in. Its CLAUDE.md explains the
//! `kanso mail` commands (the kanso-mail skill without its front matter),
//! and its settings let Claude read mail without asking each time, while
//! archiving, moving and marking still ask.

use std::path::PathBuf;

use super::cli::SKILL;

/// Reading only: these change nothing in the mailbox.
const SETTINGS: &str = r#"{
  "permissions": {
    "allow": [
      "Bash(kanso mail list:*)",
      "Bash(kanso mail search:*)",
      "Bash(kanso mail show:*)",
      "Bash(kanso mail thread:*)",
      "Bash(kanso mail folders:*)",
      "Bash(kanso outlook events:*)"
    ]
  }
}
"#;

pub fn dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.data_dir().join("kanso").join("mail"))
}

/// The skill's text without its front matter.
pub fn instructions() -> &'static str {
    SKILL
        .strip_prefix("---")
        .and_then(|rest| rest.split_once("\n---"))
        .map_or(SKILL, |(_, body)| body.trim_start())
}

/// Writes the folder's files anew, so they follow the installed Kanso.
pub fn prepare() -> std::io::Result<PathBuf> {
    let dir = dir().ok_or_else(|| std::io::Error::other("no home folder"))?;
    std::fs::create_dir_all(dir.join(".claude"))?;
    std::fs::write(dir.join("CLAUDE.md"), instructions())?;
    std::fs::write(dir.join(".claude/settings.json"), SETTINGS)?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_instructions_are_the_skill_without_its_front_matter() {
        assert!(instructions().starts_with("# Outlook mail and calendar through `kanso`"));
        let settings: serde_json::Value = serde_json::from_str(SETTINGS).unwrap();
        assert_eq!(
            settings["permissions"]["allow"].as_array().unwrap().len(),
            6
        );
    }
}
