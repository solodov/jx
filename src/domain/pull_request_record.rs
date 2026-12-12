use crate::github::ReviewerSelection;

/// Pull-request metadata normalized from either hosting provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequestRecord {
    pub number: u64,
    pub title: String,
    pub body: Option<String>,
    pub head_branch: String,
    pub base_branch: String,
    pub html_url: Option<String>,
    pub draft: bool,
    pub merged: bool,
    pub reviewers: ReviewerSelection,
}
