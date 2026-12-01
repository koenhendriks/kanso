use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Nodes<T> {
    #[serde(default = "Vec::new")]
    pub nodes: Vec<T>,
}

impl<T> Default for Nodes<T> {
    fn default() -> Self {
        Self { nodes: Vec::new() }
    }
}

#[derive(Debug, Deserialize)]
pub struct User {
    pub username: String,
    pub name: String,
}

/// A user from GraphQL carrying the global id (`gid://gitlab/User/123`),
/// for reviewers and assignees whose numeric id a write needs.
#[derive(Debug, Deserialize)]
pub struct GqlUser {
    pub id: String,
    pub username: String,
    pub name: String,
}

/// A user from the REST API, whose `id` is already numeric.
#[derive(Debug, Deserialize)]
pub struct RestUser {
    pub id: u64,
    pub username: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct Username {
    pub username: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeOnly {
    pub current_user: Option<User>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mine {
    pub current_user: Option<MineUser>,
}

#[derive(Debug, Deserialize)]
pub struct MineUser {
    /// `gid://gitlab/User/123`.
    pub id: String,
    pub username: String,
    pub name: String,
    #[serde(rename = "authoredMergeRequests", default)]
    pub authored: Nodes<Mr>,
    #[serde(rename = "reviewRequestedMergeRequests", default)]
    pub review_requested: Nodes<Mr>,
}

#[derive(Debug, Deserialize)]
pub struct ProjectMrs {
    pub project: Option<ProjectLists>,
}

#[derive(Debug, Deserialize)]
pub struct ProjectLists {
    #[serde(default)]
    pub opened: Nodes<Mr>,
    #[serde(default)]
    pub merged: Nodes<Mr>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Merged {
    pub current_user: Option<MergedUser>,
}

#[derive(Debug, Deserialize)]
pub struct MergedUser {
    pub username: String,
    pub merged: MergedPage,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergedPage {
    pub page_info: PageInfo,
    #[serde(default = "Vec::new")]
    pub nodes: Vec<Mr>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    #[serde(default)]
    pub has_next_page: bool,
}

#[derive(Debug, Deserialize)]
pub struct ByIid {
    pub project: Option<ByIidProject>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ByIidProject {
    #[serde(default)]
    pub merge_requests: Nodes<Mr>,
}

#[derive(Debug, Deserialize)]
pub struct FullPath {
    #[serde(rename = "fullPath")]
    pub full_path: String,
}

#[derive(Debug, Deserialize)]
pub struct Pipeline {
    #[serde(default)]
    pub id: Option<String>,
    pub status: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mr {
    pub iid: String,
    pub title: String,
    pub source_branch: String,
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub web_url: String,
    pub updated_at: String,
    pub merged_at: Option<String>,
    pub description: Option<String>,
    pub detailed_merge_status: Option<String>,
    pub approved: Option<bool>,
    pub approvals_left: Option<i64>,
    #[serde(default)]
    pub approved_by: Nodes<Username>,
    pub resolvable_discussions_count: Option<i64>,
    pub resolved_discussions_count: Option<i64>,
    pub conflicts: Option<bool>,
    pub head_pipeline: Option<Pipeline>,
    pub project: FullPath,
    pub author: User,
    #[serde(default)]
    pub reviewers: Nodes<GqlUser>,
    #[serde(default)]
    pub assignees: Nodes<GqlUser>,
    /// The reviewers again, under an alias, with their review state.
    #[serde(default)]
    pub review_states: Nodes<ReviewerState>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewerState {
    pub username: String,
    pub merge_request_interaction: Option<Interaction>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Interaction {
    /// `MergeRequestReviewState`, e.g. `REQUESTED_CHANGES`.
    pub review_state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Notes {
    pub project: Option<NotesProject>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotesProject {
    pub merge_request: Option<NotesMr>,
}

#[derive(Debug, Deserialize)]
pub struct NotesMr {
    #[serde(default)]
    pub notes: Nodes<NoteMeta>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteMeta {
    #[serde(default)]
    pub system: bool,
    pub created_at: Option<String>,
    pub author: Option<NoteAuthor>,
}

#[derive(Debug, Deserialize)]
pub struct NoteAuthor {
    pub username: String,
    #[serde(default)]
    pub bot: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestChanges {
    pub merge_request_request_changes: Option<MutationPayload>,
}

#[derive(Debug, Deserialize)]
pub struct MutationPayload {
    #[serde(default)]
    pub errors: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Detail {
    pub project: Option<DetailProject>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailProject {
    pub merge_request: Option<DetailMr>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailMr {
    pub description: Option<String>,
    #[serde(default)]
    pub discussions: Nodes<Discussion>,
    pub head_pipeline: Option<DetailPipeline>,
}

#[derive(Debug, Deserialize)]
pub struct Discussion {
    /// `gid://gitlab/Discussion/<id>`; REST knows it by `<id>`.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub resolvable: bool,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default)]
    pub notes: Nodes<Note>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub body: String,
    #[serde(default)]
    pub system: bool,
    pub created_at: Option<String>,
    pub author: Option<User>,
    pub position: Option<Position>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub new_path: Option<String>,
    pub new_line: Option<i64>,
    pub old_path: Option<String>,
    pub old_line: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct DetailPipeline {
    #[serde(default)]
    pub jobs: Nodes<Job>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    /// A global id such as `gid://gitlab/Ci::Build/123`.
    pub id: Option<String>,
    pub name: String,
    pub stage: Option<Stage>,
    pub web_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Stage {
    pub name: String,
}

/// A merge request as the REST API gives it: the search API leaves out
/// `head_pipeline`, a single merge request has it.
#[derive(Debug, Deserialize)]
pub struct RestMr {
    pub iid: u64,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub state: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub source_branch: String,
    #[serde(default)]
    pub web_url: String,
    pub updated_at: String,
    pub merged_at: Option<String>,
    pub detailed_merge_status: Option<String>,
    #[serde(default)]
    pub has_conflicts: bool,
    pub head_pipeline: Option<RestPipeline>,
    pub author: Option<User>,
    #[serde(default)]
    pub reviewers: Vec<RestUser>,
    #[serde(default)]
    pub assignees: Vec<RestUser>,
    pub references: Option<References>,
}

#[derive(Debug, Deserialize)]
pub struct RestPipeline {
    pub id: Option<u64>,
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct References {
    /// `group/project!iid`.
    pub full: String,
}
