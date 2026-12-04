use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct AuthTest {
    /// The workspace's address, `https://acme.slack.com/`.
    pub url: String,
    pub team: String,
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
