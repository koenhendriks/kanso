use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub account_id: String,
    pub display_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardConfiguration {
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    pub filter: BoardFilter,
    pub column_config: ColumnConfig,
}

#[derive(Debug, Deserialize)]
pub struct BoardFilter {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct ColumnConfig {
    pub columns: Vec<Column>,
}

#[derive(Debug, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(default)]
    pub statuses: Vec<StatusRef>,
}

#[derive(Debug, Deserialize)]
pub struct StatusRef {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardPage {
    #[serde(default)]
    pub values: Vec<Board>,
    #[serde(default)]
    pub is_last: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Board {
    pub id: u64,
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    pub location: Option<BoardLocation>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardLocation {
    pub project_key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SprintPage {
    #[serde(default)]
    pub values: Vec<SprintRef>,
    #[serde(default)]
    pub is_last: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SprintRef {
    pub id: u64,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPage {
    #[serde(default)]
    pub issues: Vec<Issue>,
    pub next_page_token: Option<String>,
    #[serde(default)]
    pub is_last: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct Issue {
    pub key: String,
    pub fields: IssueFields,
}

#[derive(Debug, Deserialize)]
pub struct IssueFields {
    pub summary: String,
    pub status: IssueStatus,
    pub issuetype: Option<Named>,
    pub priority: Option<Named>,
    pub assignee: Option<User>,
    pub reporter: Option<User>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub components: Vec<Named>,
    pub updated: String,
    pub description: Option<serde_json::Value>,
    pub parent: Option<ParentRef>,
    #[serde(default)]
    pub attachment: Vec<Attachment>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub filename: String,
    #[serde(default)]
    pub mime_type: String,
    /// A direct download URL on the Jira host, e.g.
    /// `.../rest/api/3/attachment/content/<id>`.
    pub content: String,
}

#[derive(Debug, Deserialize)]
pub struct ParentRef {
    pub key: String,
    pub fields: Option<ParentFields>,
}

#[derive(Debug, Deserialize)]
pub struct ParentFields {
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueStatus {
    pub id: String,
    pub name: String,
    pub status_category: StatusCategoryRef,
}

#[derive(Debug, Deserialize)]
pub struct StatusCategoryRef {
    pub key: String,
}

#[derive(Debug, Deserialize)]
pub struct Named {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct IdPage {
    #[serde(default)]
    pub issues: Vec<IssueId>,
}

#[derive(Debug, Deserialize)]
pub struct IssueId {
    pub id: String,
    pub key: String,
}

#[derive(Debug, Deserialize)]
pub struct DevSummary {
    pub summary: DevSummaryInner,
}

#[derive(Debug, Deserialize)]
pub struct DevSummaryInner {
    pub pullrequest: Option<DevSummaryPrs>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevSummaryPrs {
    #[serde(default)]
    pub by_instance_type: std::collections::HashMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct DevDetail {
    #[serde(default)]
    pub detail: Vec<DevDetailEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevDetailEntry {
    #[serde(default)]
    pub pull_requests: Vec<DevPullRequest>,
}

#[derive(Debug, Deserialize)]
pub struct DevPullRequest {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub status: String,
    pub source: Option<DevBranch>,
}

#[derive(Debug, Deserialize)]
pub struct DevBranch {
    #[serde(default)]
    pub branch: String,
}

#[derive(Debug, Deserialize)]
pub struct CommentPage {
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub total: usize,
}

#[derive(Debug, Deserialize)]
pub struct Comment {
    pub author: Option<User>,
    pub created: String,
    pub body: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct Transitions {
    #[serde(default)]
    pub transitions: Vec<Transition>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transition {
    pub id: String,
    pub name: String,
    pub to: IssueStatus,
    #[serde(default)]
    pub fields: std::collections::HashMap<String, TransitionField>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionField {
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub has_default_value: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMetaIssueTypes {
    #[serde(default)]
    pub issue_types: Vec<CreateIssueType>,
    pub total: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateIssueType {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub subtask: bool,
    pub hierarchy_level: Option<i32>,
}

/// Atlassian's schema lists the fields under both `fields` and `results`, and
/// documents only `fields`; both are read so either one works.
#[derive(Debug, Deserialize)]
pub struct CreateMetaFields {
    #[serde(default)]
    pub fields: Vec<CreateField>,
    #[serde(default)]
    pub results: Vec<CreateField>,
    pub total: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateField {
    pub field_id: String,
    pub name: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub has_default_value: bool,
}

#[derive(Debug, Deserialize)]
pub struct CreatedIssue {
    pub key: String,
}

pub const ISSUE_FIELDS: &str = "summary,status,issuetype,priority,assignee,reporter,labels,components,updated,description,parent,attachment";

/// A page of `/rest/api/3/project/search`.
#[derive(Debug, Clone, Deserialize)]
pub struct ProjectPage {
    #[serde(default)]
    pub values: Vec<ProjectRef>,
    pub total: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectRef {
    pub key: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ComponentRef {
    pub name: String,
}

/// A page of `/rest/api/3/label`.
#[derive(Debug, Clone, Deserialize)]
pub struct LabelPage {
    #[serde(default)]
    pub values: Vec<String>,
    pub total: Option<usize>,
}
