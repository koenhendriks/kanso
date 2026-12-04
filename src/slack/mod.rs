//! Slack's Web API with the session of the user's own login (see
//! `docs/SLACK.md`): who is there, and sending a message as the user.

pub mod client;
pub mod dto;

use jiff::Timestamp;
use secrecy::SecretString;

pub use client::{SlackClient, SlackError};

use crate::config::SlackConfig;
use crate::domain::slack::{Conversation, ConversationKind, Directory, SlackUser, Target};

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
