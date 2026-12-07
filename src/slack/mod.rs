//! Slack's Web API with the session of the user's own login (see
//! `docs/SLACK.md`): who is there, and sending a message as the user.

pub mod client;
pub mod dto;

use jiff::Timestamp;
use secrecy::SecretString;

pub use client::{SlackClient, SlackError};

use crate::config::SlackConfig;
use crate::domain::slack::{
    Activity, Author, Conversation, ConversationKind, Directory, File, Message, SlackUser, Target,
};

pub fn client(config: &SlackConfig) -> Result<Option<SlackClient>, String> {
    if !config.active() {
        return Ok(None);
    }
    let (Some(token), Some(cookie)) = (&config.token, &config.cookie) else {
        return Ok(None);
    };
    let token: SecretString = token.resolve().map_err(|e| format!("slack.token: {e}"))?;
    let cookie: SecretString = cookie.resolve().map_err(|e| format!("slack.cookie: {e}"))?;
    SlackClient::new(token, cookie)
        .map(Some)
        .map_err(|e| e.to_string())
}

pub async fn auth_test(client: &SlackClient) -> Result<dto::AuthTest, SlackError> {
    client.call("auth.test", &[]).await
}

/// Everyone and every conversation the user is in, for the recipient list.
pub async fn directory(client: &SlackClient) -> Result<Directory, SlackError> {
    let me = auth_test(client).await?;
    let users = client
        .pages("users.list", &[], |page: dto::Members| page.members)
        .await?
        .into_iter()
        .filter(|u| !u.deleted && !u.is_bot && u.id != "USLACKBOT")
        .map(|u| SlackUser {
            id: u.id,
            name: u.name,
            real_name: u.profile.real_name,
            display_name: u.profile.display_name,
            email: u.profile.email,
        })
        .collect();
    let conversations = client
        .pages(
            "users.conversations",
            &[
                ("types", "public_channel,private_channel,mpim,im"),
                ("exclude_archived", "true"),
            ],
            |page: dto::Channels| page.channels,
        )
        .await?
        .into_iter()
        .filter(|c| !c.is_archived)
        .map(conversation)
        .collect();
    Ok(Directory {
        team_url: me.url,
        team_id: me.team_id,
        me: me.user_id,
        users,
        conversations,
        fetched: Some(Timestamp::now()),
    })
}

fn conversation(c: dto::Channel) -> Conversation {
    let kind = match (c.is_im, c.is_mpim, c.user) {
        (true, _, Some(user)) => ConversationKind::Direct { user },
        (_, true, _) => ConversationKind::Group,
        _ => ConversationKind::Channel {
            private: c.is_private,
        },
    };
    let name = c.name.unwrap_or_default();
    // Group messages are named `mpdm-ada--bob--me-1`; the people read better.
    let name = match kind {
        ConversationKind::Group => name
            .trim_start_matches("mpdm-")
            .rsplit_once('-')
            .map_or(name.as_str(), |(people, _)| people)
            .split("--")
            .collect::<Vec<_>>()
            .join(", "),
        _ => name,
    };
    Conversation {
        id: c.id,
        kind,
        name,
        members: c.num_members,
    }
}

/// Messages a conversation shows at first; older ones are not fetched.
const HISTORY: &str = "60";

/// Where each conversation stands, by id, as the Slack app's sidebar has it.
pub async fn counts(client: &SlackClient) -> Result<Vec<(String, Activity)>, SlackError> {
    let counts: dto::Counts = client.call("client.counts", &[]).await?;
    Ok(counts
        .channels
        .into_iter()
        .chain(counts.mpims)
        .chain(counts.ims)
        .map(|c| {
            (
                c.id,
                Activity {
                    last_read: c.last_read,
                    latest: c.latest,
                    mentions: c.mention_count.max(c.dm_count),
                    unread: c.has_unreads,
                },
            )
        })
        .collect())
}

/// A conversation the cached directory does not have yet, such as a new
/// direct message.
pub async fn info(client: &SlackClient, id: &str) -> Result<Conversation, SlackError> {
    let info: dto::Info = client
        .call("conversations.info", &[("channel", id)])
        .await?;
    Ok(conversation(info.channel))
}

/// The latest messages of a conversation, oldest first.
pub async fn history(client: &SlackClient, channel: &str) -> Result<Vec<Message>, SlackError> {
    let history: dto::History = client
        .call(
            "conversations.history",
            &[("channel", channel), ("limit", HISTORY)],
        )
        .await?;
    let mut messages: Vec<Message> = history.messages.into_iter().map(message).collect();
    messages.reverse();
    Ok(messages)
}

/// A thread: its first message, then the replies.
pub async fn replies(
    client: &SlackClient,
    channel: &str,
    thread: &str,
) -> Result<Vec<Message>, SlackError> {
    let replies = client
        .pages(
            "conversations.replies",
            &[("channel", channel), ("ts", thread)],
            |page: dto::History| page.messages,
        )
        .await?;
    Ok(replies.into_iter().map(message).collect())
}

/// Posts `text` as the user, in `thread` when given; returns its `ts`.
pub async fn post(
    client: &SlackClient,
    channel: &str,
    thread: Option<&str>,
    text: &str,
) -> Result<String, SlackError> {
    let mut params = vec![("channel", channel), ("text", text)];
    if let Some(thread) = thread {
        params.push(("thread_ts", thread));
    }
    let posted: dto::Posted = client.call("chat.postMessage", &params).await?;
    Ok(posted.ts)
}

/// Replaces the text of my message `ts`.
pub async fn update(
    client: &SlackClient,
    channel: &str,
    ts: &str,
    text: &str,
) -> Result<String, SlackError> {
    let updated: dto::Posted = client
        .call(
            "chat.update",
            &[("channel", channel), ("ts", ts), ("text", text)],
        )
        .await?;
    Ok(updated.ts)
}

pub async fn delete(client: &SlackClient, channel: &str, ts: &str) -> Result<(), SlackError> {
    client
        .call::<serde_json::Value>("chat.delete", &[("channel", channel), ("ts", ts)])
        .await
        .map(|_| ())
}

/// Marks the conversation read up to `ts`, as opening it in Slack does.
pub async fn mark(client: &SlackClient, channel: &str, ts: &str) -> Result<(), SlackError> {
    client
        .call::<serde_json::Value>("conversations.mark", &[("channel", channel), ("ts", ts)])
        .await
        .map(|_| ())
}

/// Marks a thread read up to `ts` (unread from there) with what the Slack
/// web client calls for its own "Mark unread" on a reply: not part of the
/// public API, which has no thread read marker.
pub async fn mark_thread_unread(
    client: &SlackClient,
    channel: &str,
    thread: &str,
    ts: &str,
) -> Result<(), SlackError> {
    client
        .call::<serde_json::Value>(
            "subscriptions.thread.mark",
            &[
                ("channel", channel),
                ("thread_ts", thread),
                ("ts", ts),
                ("read", "0"),
            ],
        )
        .await
        .map(|_| ())
}

/// An image a message carries, scaled down like the others Kanso shows.
pub async fn image(client: &SlackClient, url: &str) -> Result<image::DynamicImage, String> {
    const MAX_SIDE: u32 = 1600;
    let bytes = client.bytes(url).await.map_err(|err| err.to_string())?;
    // A sign-in page answers with 200 too, so the bytes decide.
    tokio::task::spawn_blocking(move || {
        image::load_from_memory(&bytes)
            .map(|image| {
                if image.width().max(image.height()) > MAX_SIDE {
                    image.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
                } else {
                    image
                }
            })
            .map_err(|err| format!("not an image Slack served ({err})"))
    })
    .await
    .map_err(|err| err.to_string())?
}

fn message(m: dto::Message) -> Message {
    let author = match (m.user, m.username, m.bot_profile) {
        (Some(user), _, _) => Author::User(user),
        (None, Some(name), _) => Author::Bot(name),
        (None, None, Some(bot)) => Author::Bot(bot.name),
        (None, None, None) => Author::Bot("Slack".to_owned()),
    };
    let mut text = m.text;
    // Integrations put their message in attachments, unfurls add to it.
    for attachment in m.attachments {
        let mut parts = Vec::new();
        parts.extend(attachment.pretext);
        match (attachment.title, attachment.title_link) {
            (Some(title), Some(link)) => parts.push(format!("*<{link}|{title}>*")),
            (Some(title), None) => parts.push(format!("*{title}*")),
            _ => {}
        }
        parts.extend(attachment.text.or(attachment.fallback));
        let part = parts.join("\n");
        if !part.trim().is_empty() && !text.contains(part.trim()) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&part);
        }
    }
    Message {
        ts: m.ts,
        author,
        text,
        thread_ts: m.thread_ts,
        replies: m.reply_count,
        latest_reply: m.latest_reply,
        files: m
            .files
            .into_iter()
            .map(|f| {
                let image = f.mimetype.starts_with("image/");
                File {
                    name: if f.title.is_empty() { f.name } else { f.title },
                    url: if image {
                        f.thumb_720.or(f.thumb_480).or(f.url_private)
                    } else {
                        f.url_private
                    },
                    image,
                    permalink: f.permalink,
                }
            })
            .collect(),
        edited: m.edited.is_some(),
    }
}

/// Posts `text` (mrkdwn) as the user and returns the message's permalink.
pub async fn send(client: &SlackClient, to: &Target, text: &str) -> Result<String, SlackError> {
    let channel = match to {
        Target::Conversation(id) => id.clone(),
        Target::Person(user) => {
            let opened: dto::Opened = client
                .call("conversations.open", &[("users", user)])
                .await?;
            opened.channel.id
        }
    };
    let posted: dto::Posted = client
        .call(
            "chat.postMessage",
            &[
                ("channel", &channel),
                ("text", text),
                ("unfurl_links", "true"),
            ],
        )
        .await?;
    match client
        .call::<dto::Permalink>(
            "chat.getPermalink",
            &[("channel", &posted.channel), ("message_ts", &posted.ts)],
        )
        .await
    {
        Ok(link) => Ok(link.permalink),
        // Sent is what matters; the link only lets it be opened later.
        Err(err) => {
            tracing::warn!(%err, "sent to Slack, but could not get the message's link");
            Ok(String::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{body_string_contains, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn ok(body: serde_json::Value) -> ResponseTemplate {
        let mut body = body;
        body["ok"] = json!(true);
        ResponseTemplate::new(200).set_body_json(body)
    }

    async fn client(server: &MockServer) -> SlackClient {
        SlackClient::with_api(
            &server.uri(),
            SecretString::from("xoxc-1"),
            SecretString::from("d"),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn reads_the_directory() {
        let server = MockServer::start().await;
        Mock::given(path("/auth.test"))
            .respond_with(ok(json!({
                "url": "https://acme.slack.com/", "team": "Acme", "team_id": "T1",
                "user": "me", "user_id": "U0"
            })))
            .mount(&server)
            .await;
        Mock::given(path("/users.list"))
            .respond_with(ok(json!({"members": [
                {"id": "U1", "name": "ada", "profile": {"real_name": "Ada L", "display_name": "", "email": "ada@acme.nl"}},
                {"id": "U2", "name": "bot", "is_bot": true, "profile": {}},
                {"id": "U3", "name": "gone", "deleted": true, "profile": {}}
            ]})))
            .mount(&server)
            .await;
        Mock::given(path("/users.conversations"))
            .and(body_string_contains("types=public_channel"))
            .respond_with(ok(json!({"channels": [
                {"id": "C1", "name": "dev", "is_private": false, "num_members": 4},
                {"id": "D1", "is_im": true, "user": "U1"},
                {"id": "G1", "name": "mpdm-ada--bob--me-1", "is_mpim": true}
            ]})))
            .mount(&server)
            .await;
        let directory = directory(&client(&server).await).await.unwrap();
        assert_eq!(directory.me, "U0");
        assert_eq!(directory.team_id, "T1");
        assert_eq!(directory.users.len(), 1);
        assert_eq!(directory.users[0].email.as_deref(), Some("ada@acme.nl"));
        let names: Vec<_> = directory
            .conversations
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["dev", "", "ada, bob, me"]);
        assert_eq!(
            directory.conversations[1].kind,
            ConversationKind::Direct { user: "U1".into() }
        );
    }

    #[tokio::test]
    async fn reads_history_oldest_first_with_files_and_attachments() {
        let server = MockServer::start().await;
        Mock::given(path("/conversations.history"))
            .and(body_string_contains("channel=C1"))
            .respond_with(ok(json!({"messages": [
                {"ts": "2.0", "username": "GitLab", "text": "",
                 "attachments": [{"title": "Pipeline failed", "title_link": "https://git/p/1", "text": "phpunit"}]},
                {"ts": "1.0", "user": "U1", "text": "look", "thread_ts": "1.0", "reply_count": 2,
                 "files": [{"name": "a.png", "title": "shot", "mimetype": "image/png",
                            "url_private": "https://files.slack.com/a.png", "thumb_720": "https://files.slack.com/a_720.png"}]}
            ]})))
            .mount(&server)
            .await;
        let messages = history(&client(&server).await, "C1").await.unwrap();
        assert_eq!(messages[0].ts, "1.0");
        assert!(messages[0].is_thread());
        assert_eq!(
            messages[0].files[0].url.as_deref(),
            Some("https://files.slack.com/a_720.png")
        );
        assert_eq!(messages[1].author, Author::Bot("GitLab".into()));
        assert_eq!(
            messages[1].text,
            "*<https://git/p/1|Pipeline failed>*\nphpunit"
        );
    }

    #[tokio::test]
    async fn counts_cover_channels_and_direct_messages() {
        let server = MockServer::start().await;
        Mock::given(path("/client.counts"))
            .respond_with(ok(json!({
                "channels": [{"id": "C1", "last_read": "1.0", "latest": "2.0", "has_unreads": true, "mention_count": 1}],
                "ims": [{"id": "D1", "dm_count": 3, "has_unreads": true}]
            })))
            .mount(&server)
            .await;
        let counts = counts(&client(&server).await).await.unwrap();
        assert_eq!(counts.len(), 2);
        assert_eq!(counts[0].1.mentions, 1);
        assert_eq!(counts[1].0, "D1");
        assert_eq!(counts[1].1.mentions, 3);
    }

    #[tokio::test]
    async fn sends_to_a_person_through_their_direct_message() {
        let server = MockServer::start().await;
        Mock::given(path("/conversations.open"))
            .and(body_string_contains("users=U1"))
            .respond_with(ok(json!({"channel": {"id": "D1"}})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/chat.postMessage"))
            .and(body_string_contains("channel=D1"))
            .respond_with(ok(json!({"channel": "D1", "ts": "1.2"})))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/chat.getPermalink"))
            .and(body_string_contains("message_ts=1.2"))
            .respond_with(ok(
                json!({"permalink": "https://acme.slack.com/archives/D1/p12"}),
            ))
            .mount(&server)
            .await;
        let link = send(&client(&server).await, &Target::Person("U1".into()), "hi")
            .await
            .unwrap();
        assert_eq!(link, "https://acme.slack.com/archives/D1/p12");
    }
}
