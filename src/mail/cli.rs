//! `kanso mail`: sign in, and the commands Claude (and scripts) use to read
//! and change mail. `--json` prints what Kanso knows of each message; the
//! default is a short table for people.

use color_eyre::Result;
use color_eyre::eyre::{WrapErr, eyre};
use secrecy::ExposeSecret;
use serde_json::{Value, json};

use super::{FlagChange, MailClient, Query};
use crate::cli::{MailCommand, MailFilter};
use crate::config;
use crate::domain::mail::{MailBody, MailMessage, strip_quoted};
use crate::paths::Paths;

pub const SKILL: &str = include_str!("../../skills/kanso-mail/SKILL.md");

pub async fn login(paths: &Paths) -> Result<()> {
    let doc = config::ConfigDoc::open(&paths.config)?;
    let mail = doc.to_config().map(|c| c.mail).unwrap_or_default();
    let http = super::http()?;
    let prompt = super::auth::device_start(&http, &mail.tenant, &mail.client_id).await?;
    println!(
        "Open {} and enter {}, then sign in with your work account.",
        prompt.verification_uri, prompt.user_code
    );
    let tokens = super::auth::device_wait(&http, &mail.tenant, &mail.client_id, &prompt).await?;
    let user = tokens
        .user
        .clone()
        .ok_or_else(|| eyre!("Microsoft did not say which mailbox was signed in"))?;
    let refresh = tokens
        .refresh
        .as_ref()
        .ok_or_else(|| eyre!("Microsoft sent no refresh token"))?;
    config::store_in_keyring(config::MAIL_REFRESH_KEYRING_ENTRY, refresh.expose_secret())?;

    let mut doc = config::ConfigDoc::open(&paths.config)?;
    doc.set_bool("mail", "enabled", true);
    // The same sign-in reads the calendar over Exchange.
    doc.set_bool("outlook", "enabled", true);
    doc.set_str("mail", "user", &user);
    doc.set_secret(
        "mail",
        "refresh",
        &config::SecretSource::Keyring {
            keyring: config::MAIL_REFRESH_KEYRING_ENTRY.to_owned(),
        },
    );
    doc.save().wrap_err("saving the config")?;
    tracing::info!("signed in to mail");

    let client = client(paths)?;
    let unread = client
        .list(
            "INBOX",
            &Query {
                unread: true,
                ..Query::default()
            },
            10_000,
        )
        .await?
        .len();
    println!("Mail: signed in as {user}, {unread} unread in the inbox.");
    println!("A running Kanso picks it up when restarted.");
    Ok(())
}

fn client(paths: &Paths) -> Result<MailClient> {
    let config = config::load(&paths.config)?;
    match super::client(&config.mail) {
        Ok(Some(client)) => Ok(client),
        Ok(None) => Err(eyre!("Mail is not signed in; run kanso mail login")),
        Err(err) => Err(eyre!(err)),
    }
}

fn query(filter: &MailFilter) -> Query {
    Query {
        from: filter.from.clone(),
        to: filter.to.clone(),
        subject: filter.subject.clone(),
        text: filter.text.clone(),
        since: filter.since,
        before: filter.before,
        unread: filter.unread,
        flagged: filter.flagged,
    }
}

fn with_body(message: &MailMessage, body: &MailBody, text: String) -> Value {
    let mut value = serde_json::to_value(message).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.insert("text".into(), Value::String(text));
        map.insert("attachment_names".into(), json!(body.attachment_names));
    }
    value
}

fn line(m: &MailMessage) -> String {
    let date = m
        .date
        .map(|d| {
            d.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default();
    let marks = format!(
        "{}{}{}",
        if m.seen { ' ' } else { '●' },
        if m.flagged { '⚑' } else { ' ' },
        if m.answered { '↩' } else { ' ' }
    );
    format!(
        "{:>7}  {date}  {marks}  {:<28}  {}",
        m.uid,
        m.from.label().chars().take(28).collect::<String>(),
        m.subject
    )
}

fn print_json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

pub async fn run(paths: &Paths, command: MailCommand) -> Result<()> {
    if let MailCommand::Skill { print } = command {
        return skill(print);
    }
    let client = client(paths)?;
    match command {
        MailCommand::Login | MailCommand::Skill { .. } => unreachable!("handled above"),
        MailCommand::Folders { json } => {
            let folders = client.folders().await?;
            if json {
                return print_json(&folders);
            }
            for f in folders {
                match f.role {
                    Some(role) => println!("{}  ({role})", f.name),
                    None => println!("{}", f.name),
                }
            }
        }
        MailCommand::List {
            filter,
            limit,
            json,
        } => {
            let found = client.list(&filter.folder, &query(&filter), limit).await?;
            if json {
                return print_json(&found);
            }
            for m in &found {
                println!("{}", line(m));
            }
        }
        MailCommand::Show { uid, folder, json } => {
            let (message, body) = client.message(&folder, uid).await?;
            if json {
                return print_json(&with_body(&message, &body, body.text.clone()));
            }
            println!("{}\n", line(&message));
            println!("From: {}", message.from.full());
            if !message.to.is_empty() {
                let to: Vec<String> = message.to.iter().map(|a| a.full()).collect();
                println!("To: {}", to.join(", "));
            }
            if !body.attachment_names.is_empty() {
                println!("Attachments: {}", body.attachment_names.join(", "));
            }
            println!("\n{}", body.text);
        }
        MailCommand::Thread {
            uid,
            folder,
            full,
            json,
        } => {
            let thread = client.thread(&folder, uid).await?;
            let text = |body: &MailBody| {
                if full {
                    body.text.clone()
                } else {
                    strip_quoted(&body.text)
                }
            };
            if json {
                let messages: Vec<Value> = thread
                    .iter()
                    .map(|(m, b)| with_body(m, b, text(b)))
                    .collect();
                return print_json(&json!({
                    "conversation": thread.first().map(|(m, _)| m.conversation.clone()),
                    "messages": messages,
                }));
            }
            for (m, b) in &thread {
                println!("── {} ({})", line(m).trim(), m.folder);
                println!("{}\n", text(b));
            }
        }
        MailCommand::Archive(uids) => {
            let to = client.archive(&uids.folder, &uids.uids).await?;
            tracing::info!(count = uids.uids.len(), to = %to, "mail archived");
            println!("Archived {} to {to}.", count(uids.uids.len()));
        }
        MailCommand::Move { uids, to } => {
            client.move_to(&uids.folder, &uids.uids, &to).await?;
            tracing::info!(count = uids.uids.len(), to = %to, "mail moved");
            println!("Moved {} to {to}.", count(uids.uids.len()));
        }
        MailCommand::Read(uids) => flags(&client, uids, FlagChange::Read, "read").await?,
        MailCommand::Unread(uids) => flags(&client, uids, FlagChange::Unread, "unread").await?,
        MailCommand::Flag(uids) => flags(&client, uids, FlagChange::Flag, "flagged").await?,
        MailCommand::Unflag(uids) => flags(&client, uids, FlagChange::Unflag, "unflagged").await?,
    }
    Ok(())
}

fn count(n: usize) -> String {
    if n == 1 {
        "1 message".into()
    } else {
        format!("{n} messages")
    }
}

async fn flags(
    client: &MailClient,
    uids: crate::cli::MailUids,
    change: FlagChange,
    done: &str,
) -> Result<()> {
    client.set_flags(&uids.folder, &uids.uids, change).await?;
    tracing::info!(count = uids.uids.len(), change = ?change, "mail flags set");
    println!("Marked {} {done}.", count(uids.uids.len()));
    Ok(())
}

/// Where Claude Code looks for the user's own skills.
pub fn skill_path() -> Option<std::path::PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().join(".claude/skills/kanso-mail/SKILL.md"))
}

/// Brings an installed kanso-mail skill up to this version's, so the
/// commands Claude is told about are the ones this `kanso` has. One that
/// is not installed stays so: installing is `kanso mail skill`. Whether it
/// was rewritten.
pub fn refresh_skill(path: &std::path::Path) -> std::io::Result<bool> {
    match std::fs::read_to_string(path) {
        Ok(installed) if installed == SKILL => Ok(false),
        Ok(_) => std::fs::write(path, SKILL).map(|()| true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

fn skill(print: bool) -> Result<()> {
    if print {
        print!("{SKILL}");
        return Ok(());
    }
    let path = skill_path().ok_or_else(|| eyre!("no home folder"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, SKILL).wrap_err_with(|| format!("writing {}", path.display()))?;
    println!("Installed the kanso-mail skill in {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_skill_is_brought_up_to_date_and_a_missing_one_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("SKILL.md");
        assert!(!refresh_skill(&path).unwrap());
        assert!(!path.exists(), "not installed: not installed by a refresh");

        std::fs::write(&path, "an older skill").unwrap();
        assert!(refresh_skill(&path).unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), SKILL);
        assert!(!refresh_skill(&path).unwrap(), "already current");
    }
}
