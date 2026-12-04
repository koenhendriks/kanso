use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct AuthTest {
    /// The workspace's address, `https://acme.slack.com/`.
    pub url: String,
    pub team: String,
    #[serde(default)]
    pub team_id: String,
    pub user: String,
    pub user_id: String,
}

#[derive(Debug, Deserialize)]
pub struct Members {
    #[serde(default)]
    pub members: Vec<User>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct User {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub profile: Profile,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Profile {
    #[serde(default)]
    pub real_name: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Channels {
    #[serde(default)]
    pub channels: Vec<Channel>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Channel {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub is_im: bool,
    #[serde(default)]
    pub is_mpim: bool,
    #[serde(default)]
    pub is_private: bool,
    #[serde(default)]
    pub is_archived: bool,
    /// The other person of a direct message.
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub num_members: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct Opened {
    pub channel: OpenedChannel,
}

#[derive(Debug, Deserialize)]
pub struct OpenedChannel {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct Posted {
    pub channel: String,
    pub ts: String,
}

#[derive(Debug, Deserialize)]
pub struct Permalink {
    pub permalink: String,
}

/// `client.counts`, what the Slack web client asks for its sidebar: per
/// conversation what was last read and what came last. Not part of the
/// public API, so every field is optional.
#[derive(Debug, Default, Deserialize)]
pub struct Counts {
    #[serde(default)]
    pub channels: Vec<Count>,
    #[serde(default)]
    pub mpims: Vec<Count>,
    #[serde(default)]
    pub ims: Vec<Count>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Count {
    pub id: String,
    #[serde(default)]
    pub last_read: Option<String>,
    #[serde(default)]
    pub latest: Option<String>,
    #[serde(default)]
    pub mention_count: u32,
    #[serde(default)]
    pub dm_count: u32,
    #[serde(default)]
    pub has_unreads: bool,
}

#[derive(Debug, Deserialize)]
pub struct Info {
    pub channel: Channel,
}

#[derive(Debug, Deserialize)]
pub struct History {
    #[serde(default)]
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Message {
    pub ts: String,
    #[serde(default)]
    pub user: Option<String>,
    /// A bot's or an integration's name, for messages without a user.
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub bot_profile: Option<BotProfile>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub thread_ts: Option<String>,
    #[serde(default)]
    pub reply_count: u32,
    #[serde(default)]
    pub latest_reply: Option<String>,
    #[serde(default)]
    pub files: Vec<File>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub edited: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BotProfile {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct File {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub mimetype: String,
    #[serde(default)]
    pub url_private: Option<String>,
    #[serde(default)]
    pub thumb_720: Option<String>,
    #[serde(default)]
    pub thumb_480: Option<String>,
    #[serde(default)]
    pub permalink: Option<String>,
}

/// An unfurl or a bot's message body.
#[derive(Debug, Clone, Deserialize)]
pub struct Attachment {
    #[serde(default)]
    pub pretext: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub title_link: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub fallback: Option<String>,
}
