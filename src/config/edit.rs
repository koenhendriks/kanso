//! Format-preserving reads and writes of the config file, used by the setup
//! wizard and in-app prompts. Only the keys being set are touched; comments
//! and layout written by the user survive.

use std::io::Write;
use std::path::{Path, PathBuf};

use toml_edit::{ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, value};

use super::settings::RepoField;
use super::{ConfigError, RepoConfig, SecretSource};

const HEADER: &str = "# Kanso configuration. Written by Kanso; safe to edit by hand.\n\
# config.example.toml in the Kanso repository documents every option.\n\n";

pub struct ConfigDoc {
    path: PathBuf,
    doc: DocumentMut,
    is_new: bool,
}

/// What the app cannot start without, as found in the config file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Missing {
    /// Why Jira cannot be reached with the current settings, if it cannot.
    pub connection: Option<String>,
    pub board: bool,
    pub repos: bool,
    /// No `[gitlab]` section at all. An empty host means the user turned
    /// GitLab off, which is a choice rather than something missing.
    pub gitlab: bool,
    /// No `[slack]` section: neither logged in nor skipped.
    pub slack: bool,
}

impl Missing {
    pub fn needs_setup(&self) -> bool {
        self.connection.is_some() || self.board || self.gitlab || self.slack
    }

    /// Only the Slack login, for `kanso slack login`.
    pub fn slack_only() -> Self {
        Self {
            slack: true,
            ..Self::default()
        }
    }
}

impl ConfigDoc {
    /// A missing file is an empty document. A file that is not valid TOML is
    /// an error: rewriting it would destroy whatever the user was editing.
    pub fn open(path: &Path) -> Result<Self, ConfigError> {
        let (text, is_new) = match std::fs::read_to_string(path) {
            Ok(text) => (text, false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), true),
            Err(source) => {
                return Err(ConfigError::Read {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        let doc = text.parse::<DocumentMut>().map_err(|e| {
            ConfigError::Invalid(format!("{} is not valid TOML: {e}", path.display()))
        })?;
        Ok(Self {
            path: path.to_owned(),
            doc,
            is_new,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn missing(&self) -> Missing {
        Missing {
            connection: self.connection_problem(),
            board: self.int("jira", "board_id").is_none(),
            repos: !self.has_repos(),
            gitlab: self.doc.get("gitlab").is_none(),
            slack: self.doc.get("slack").is_none(),
        }
    }

    fn connection_problem(&self) -> Option<String> {
        let host = self.str("jira", "host").unwrap_or_default();
        if !(host.starts_with("https://") || host.starts_with("http://")) {
            return Some("Jira site is not set".into());
        }
        if self.str("jira", "email").is_none_or(str::is_empty) {
            return Some("Jira email is not set".into());
        }
        match self.secret("jira", "token") {
            None => Some("Jira API token is not set".into()),
            Some(source) => source.resolve().err().map(|e| e.to_string()),
        }
    }

    pub fn str(&self, table: &str, key: &str) -> Option<&str> {
        self.doc.get(table)?.get(key)?.as_str()
    }

    pub fn int(&self, table: &str, key: &str) -> Option<i64> {
        self.doc.get(table)?.get(key)?.as_integer()
    }

    pub fn secret(&self, table: &str, key: &str) -> Option<SecretSource> {
        let item = self.doc.get(table)?.get(key)?;
        let value = item.as_value()?;
        #[derive(serde::Deserialize)]
        struct Wrapper {
            v: SecretSource,
        }
        toml::from_str::<Wrapper>(&format!("v = {value}"))
            .ok()
            .map(|w| w.v)
    }

    pub fn has_repos(&self) -> bool {
        self.doc
            .get("repos")
            .and_then(Item::as_array_of_tables)
            .is_some_and(|repos| !repos.is_empty())
    }

    pub fn repo_paths(&self) -> Vec<String> {
        self.doc
            .get("repos")
            .and_then(Item::as_array_of_tables)
            .map(|repos| {
                repos
                    .iter()
                    .filter_map(|r| r.get("path").and_then(Item::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn repo_names(&self) -> Vec<String> {
        self.doc
            .get("repos")
            .and_then(Item::as_array_of_tables)
            .map(|repos| {
                repos
                    .iter()
                    .filter_map(|r| r.get("name").and_then(Item::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A value as the settings screen shows it: strings as they are,
    /// numbers and booleans written out, arrays joined with ", ".
    /// A key's value as text; `table` may be nested (`notifications.sounds`).
    pub fn text(&self, table: &str, key: &str) -> Option<String> {
        let mut parts = table.split('.');
        let mut item = self.doc.get(parts.next()?)?;
        for part in parts {
            item = item.get(part)?;
        }
        let value = item.get(key)?.as_value()?;
        Some(match value {
            toml_edit::Value::String(s) => s.value().clone(),
            toml_edit::Value::Integer(i) => i.value().to_string(),
            toml_edit::Value::Boolean(b) => b.value().to_string(),
            toml_edit::Value::Array(items) => items
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            other => other.to_string().trim().to_owned(),
        })
    }

    pub fn set_list(&mut self, table: &str, key: &str, values: &[String]) {
        let array: toml_edit::Array = values.iter().map(String::as_str).collect();
        self.put(table, key, value(array));
    }

    /// Sets a key, keeping the comments around it: `insert` would replace
    /// the key and drop a comment line above it and one behind its value.
    fn put(&mut self, table: &str, key: &str, new: Item) {
        let table = self.table(table);
        match (table.get_mut(key), new) {
            (Some(Item::Value(old)), Item::Value(mut fresh)) => {
                *fresh.decor_mut() = old.decor().clone();
                *old = fresh;
            }
            (_, new) => {
                table.insert(key, new);
            }
        }
    }

    /// Back to the default by leaving the key out.
    /// Removes a key, and a nested table it leaves empty.
    pub fn remove(&mut self, table: &str, key: &str) {
        let (parent, nested) = match table.split_once('.') {
            Some((parent, nested)) => (parent, Some(nested)),
            None => (table, None),
        };
        let Some(outer) = self.doc.get_mut(parent).and_then(Item::as_table_like_mut) else {
            return;
        };
        let Some(nested) = nested else {
            outer.remove(key);
            return;
        };
        let Some(inner) = outer.get_mut(nested).and_then(Item::as_table_like_mut) else {
            return;
        };
        inner.remove(key);
        if inner.is_empty() {
            outer.remove(nested);
        }
    }

    /// The config this document would load as, checked like `config::load`.
    pub fn to_config(&self) -> Result<super::Config, ConfigError> {
        let config: super::Config =
            toml::from_str(&self.doc.to_string()).map_err(|source| ConfigError::Parse {
                path: self.path.clone(),
                source: Box::new(source),
            })?;
        super::validate(&config)?;
        Ok(config)
    }

    pub fn set_str(&mut self, table: &str, key: &str, v: &str) {
        self.put(table, key, value(v));
    }

    pub fn set_int(&mut self, table: &str, key: &str, v: i64) {
        self.put(table, key, value(v));
    }

    pub fn set_bool(&mut self, table: &str, key: &str, v: bool) {
        self.put(table, key, value(v));
    }

    pub fn set_secret(&mut self, table: &str, key: &str, source: &SecretSource) {
        let item = match source {
            SecretSource::Plain(token) => value(token.as_str()),
            SecretSource::Env { env } => {
                let mut t = InlineTable::new();
                t.insert("env", env.as_str().into());
                value(t)
            }
            SecretSource::Cmd { cmd } => {
                let mut t = InlineTable::new();
                t.insert("cmd", cmd.as_str().into());
                value(t)
            }
            SecretSource::Keyring { keyring } => {
                let mut t = InlineTable::new();
                t.insert("keyring", keyring.as_str().into());
                value(t)
            }
        };
        self.put(table, key, item);
    }

    pub fn add_repo(&mut self, name: &str, path: &str) {
        let entry = self
            .doc
            .entry("repos")
            .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()));
        if !entry.is_array_of_tables() {
            *entry = Item::ArrayOfTables(ArrayOfTables::new());
        }
        let mut repo = Table::new();
        repo.insert("name", value(name));
        repo.insert("path", value(path));
        if let Some(repos) = entry.as_array_of_tables_mut() {
            repos.push(repo);
        }
    }

    /// Writes the Slack view's groups as `[[slack.groups]]`, in order,
    /// replacing what was there; none leaves the key out.
    pub fn set_slack_groups(&mut self, groups: &[super::SlackGroup]) {
        let table = self.table("slack");
        if groups.is_empty() {
            table.remove("groups");
            return;
        }
        let mut list = ArrayOfTables::new();
        for group in groups {
            let mut entry = Table::new();
            entry.insert("name", value(group.name.as_str()));
            let conversations: toml_edit::Array =
                group.conversations.iter().map(String::as_str).collect();
            entry.insert("conversations", value(conversations));
            list.push(entry);
        }
        table.insert("groups", Item::ArrayOfTables(list));
    }

    /// Takes the `[[repos]]` entry named `name` out, its match rules and
    /// commands with it. False when there is none.
    pub fn remove_repo(&mut self, name: &str) -> bool {
        let Some(repos) = self
            .doc
            .get_mut("repos")
            .and_then(Item::as_array_of_tables_mut)
        else {
            return false;
        };
        let at = repos
            .iter()
            .position(|r| r.get("name").and_then(Item::as_str) == Some(name));
        match at {
            Some(at) => {
                repos.remove(at);
                true
            }
            None => false,
        }
    }

    /// Writes `field` of `repo` to the `[[repos]]` entry with its name,
    /// leaving the key out when it is empty or off, and `match` too once
    /// it has no rules left. False when there is no such entry.
    pub fn set_repo_field(&mut self, repo: &RepoConfig, field: RepoField) -> bool {
        let entry = self
            .doc
            .get_mut("repos")
            .and_then(Item::as_array_of_tables_mut)
            .and_then(|repos| {
                repos
                    .iter_mut()
                    .find(|r| r.get("name").and_then(Item::as_str) == Some(repo.name.as_str()))
            });
        let Some(entry) = entry else {
            return false;
        };
        let (parent, key) = field.key();
        let table: &mut dyn TableLike = match parent {
            None => entry,
            Some(parent) => {
                let item = entry
                    .entry(parent)
                    .or_insert_with(|| value(InlineTable::new()));
                if item.as_table_like().is_none() {
                    *item = value(InlineTable::new());
                }
                item.as_table_like_mut().expect("just ensured a table")
            }
        };
        match field.value(repo) {
            Some(new) => match table.get_mut(key) {
                // Keeps a comment above the key and behind its value.
                Some(Item::Value(old)) => {
                    let decor = old.decor().clone();
                    *old = new;
                    *old.decor_mut() = decor;
                }
                _ => {
                    table.insert(key, Item::Value(new));
                }
            },
            None => {
                table.remove(key);
            }
        }
        if let Some(parent) = parent {
            match entry.get_mut(parent) {
                Some(item) if item.as_table_like().is_some_and(|t| t.is_empty()) => {
                    entry.remove(parent);
                }
                // A key added to an inline table keeps the spacing of the
                // last one, leaving `["a"] , b = …`.
                Some(item) => {
                    if let Some(inline) = item.as_inline_table_mut() {
                        inline.fmt();
                    }
                }
                None => {}
            }
        }
        true
    }

    fn table(&mut self, name: &str) -> &mut dyn TableLike {
        let is_new = self.is_new && self.doc.is_empty();
        let first = name.split('.').next().unwrap_or(name);
        let item = self.doc.entry(first).or_insert_with(|| {
            let mut table = Table::new();
            if is_new {
                table.decor_mut().set_prefix(HEADER);
            }
            Item::Table(table)
        });
        if item.as_table_like().is_none() {
            *item = Item::Table(Table::new());
        }
        let mut table = item.as_table_like_mut().expect("just ensured a table");
        // A nested table (`notifications.sounds`) is made under its parent.
        for part in name.split('.').skip(1) {
            if table.get(part).and_then(Item::as_table_like).is_none() {
                table.insert(part, Item::Table(Table::new()));
            }
            table = table
                .get_mut(part)
                .and_then(Item::as_table_like_mut)
                .expect("just ensured a table");
        }
        table
    }

    /// Writes atomically with owner-only permissions, since the file may hold a token.
    pub fn save(&mut self) -> std::io::Result<()> {
        let result = self.write();
        match &result {
            Ok(()) => tracing::info!(path = %self.path.display(), "config saved"),
            Err(err) => {
                tracing::warn!(path = %self.path.display(), %err, "could not save the config")
            }
        }
        result
    }

    fn write(&mut self) -> std::io::Result<()> {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let dir = self.path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".config.toml.{}.tmp", std::process::id()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(self.doc.to_string().as_bytes())?;
        file.sync_all()?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp, &self.path)?;
        self.is_new = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn missing_file_needs_everything() {
        let tmp = TempDir::new().unwrap();
        let doc = ConfigDoc::open(&tmp.path().join("config.toml")).unwrap();
        let missing = doc.missing();
        assert_eq!(missing.connection.as_deref(), Some("Jira site is not set"));
        assert!(missing.board && missing.repos && missing.gitlab && missing.slack);
        assert!(missing.needs_setup());
    }

    #[test]
    fn unresolvable_token_counts_as_missing_connection() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(
            &path,
            "[jira]\nhost = \"https://x.atlassian.net\"\nemail = \"a@b.c\"\ntoken = { env = \"KANSO_TEST_UNSET_VAR\" }\nboard_id = 3\n",
        )
        .unwrap();
        let missing = ConfigDoc::open(&path).unwrap().missing();
        assert!(missing.connection.unwrap().contains("KANSO_TEST_UNSET_VAR"));
        assert!(!missing.board);
    }

    #[test]
    fn writes_preserve_comments_and_produce_a_loadable_config() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(
            &path,
            "# my notes\n[ui]\ndefault_scope = \"all\" # keep this\n",
        )
        .unwrap();

        let mut doc = ConfigDoc::open(&path).unwrap();
        doc.set_str("jira", "host", "https://x.atlassian.net");
        doc.set_str("jira", "email", "a@b.c");
        doc.set_secret(
            "jira",
            "token",
            &SecretSource::Cmd {
                cmd: "echo tok".into(),
            },
        );
        doc.set_int("jira", "board_id", 7);
        doc.set_bool("jira", "only_active_sprint", false);
        doc.add_repo("api", "~/Code/api");
        doc.set_str("gitlab", "host", "");
        doc.set_bool("slack", "enabled", false);
        doc.save().unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# my notes\n[ui]\ndefault_scope = \"all\" # keep this\n"));
        assert!(text.contains("token = { cmd = \"echo tok\" }"));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        let config = crate::config::load(&path).unwrap();
        assert_eq!(config.jira.board_id, 7);
        assert!(!config.jira.only_active_sprint);
        assert_eq!(config.repos[0].name, "api");
        assert_eq!(
            ConfigDoc::open(&path).unwrap().missing(),
            Missing::default()
        );
    }

    #[test]
    fn slack_groups_are_written_under_slack_and_read_back() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "[slack]\nenabled = true # mine\n").unwrap();
        let groups = vec![
            crate::config::SlackGroup {
                name: "Dev Teams".into(),
                conversations: vec!["#team-birch".into(), "#team-otter".into()],
            },
            crate::config::SlackGroup {
                name: "Favorites".into(),
                conversations: vec!["@mila".into()],
            },
        ];
        let mut doc = ConfigDoc::open(&path).unwrap();
        doc.set_slack_groups(&groups);
        doc.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("enabled = true # mine"), "{text}");
        assert!(
            text.contains("[[slack.groups]]\nname = \"Dev Teams\"\nconversations = [\"#team-birch\", \"#team-otter\"]"),
            "{text}"
        );
        #[derive(serde::Deserialize)]
        struct File {
            slack: crate::config::SlackConfig,
        }
        let file: File = toml::from_str(&text).unwrap();
        assert_eq!(file.slack.groups, groups);

        let mut doc = ConfigDoc::open(&path).unwrap();
        doc.set_slack_groups(&[]);
        doc.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("groups"), "{text}");
    }

    #[test]
    fn a_repo_is_removed_by_name_and_the_others_stay() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(
            &path,
            "[[repos]]\nname = \"api\"\npath = \"~/Code/api\"\n\n# the shop\n[[repos]]\nname = \"shop\"\npath = \"~/Code/shop\"\npost_worktree = [\"composer install\"]\n",
        )
        .unwrap();
        let mut doc = ConfigDoc::open(&path).unwrap();
        assert!(!doc.remove_repo("web"));
        assert!(doc.remove_repo("api"));
        doc.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("api"), "{text}");
        assert!(
            text.contains("# the shop\n[[repos]]\nname = \"shop\""),
            "{text}"
        );
        assert_eq!(ConfigDoc::open(&path).unwrap().repo_names(), ["shop"]);
    }

    #[test]
    fn repo_fields_are_written_key_by_key() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(
            &path,
            "[[repos]]\nname = \"riverfront\"\npath = \"~/Code/riverfront\" # the shop\nmatch = { components = [\"Shop\"] } # ours\n\n[[repos]]\nname = \"api\"\npath = \"~/Code/api\"\n",
        )
        .unwrap();
        let config = |text: &str| -> crate::config::Config {
            toml::from_str(&format!(
                "[jira]\nhost = \"https://x\"\nemail = \"a\"\ntoken = \"t\"\nboard_id = 1\n{text}"
            ))
            .unwrap()
        };
        let mut repo = config(&std::fs::read_to_string(&path).unwrap()).repos[0].clone();
        let mut doc = ConfigDoc::open(&path).unwrap();
        let mut stranger = repo.clone();
        stranger.name = "web".into();
        assert!(!doc.set_repo_field(&stranger, RepoField::Aliases));

        RepoField::Aliases.change(&mut repo, Some("rf, front"));
        RepoField::Labels.change(&mut repo, Some("shop"));
        RepoField::Default.change(&mut repo, Some(""));
        for field in [RepoField::Aliases, RepoField::Labels, RepoField::Default] {
            assert!(doc.set_repo_field(&repo, field));
        }
        doc.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("path = \"~/Code/riverfront\" # the shop\n"),
            "{text}"
        );
        assert!(
            text.contains(r#"match = { components = ["Shop"], labels = ["shop"] } # ours"#),
            "{text}"
        );
        let read = config(&text);
        assert_eq!(read.repos[0].aliases, ["rf", "front"]);
        assert!(read.repos[0].default);
        assert!(
            read.repos[1].aliases.is_empty(),
            "the other repo is left alone"
        );

        for field in [RepoField::Components, RepoField::Labels, RepoField::Aliases] {
            field.change(&mut repo, None);
            assert!(doc.set_repo_field(&repo, field));
        }
        doc.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("match") && !text.contains("aliases"),
            "{text}"
        );
    }

    #[test]
    fn new_file_starts_with_a_header() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("sub/config.toml");
        let mut doc = ConfigDoc::open(&path).unwrap();
        doc.set_str("jira", "host", "https://x.atlassian.net");
        doc.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Kanso configuration."), "{text}");
        assert!(text.contains("[jira]\nhost = \"https://x.atlassian.net\""));
    }

    #[test]
    fn invalid_toml_is_refused_not_overwritten() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "[jira\nhost = ").unwrap();
        assert!(ConfigDoc::open(&path).is_err());
    }
}
