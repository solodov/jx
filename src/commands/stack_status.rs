use super::*;
use crate::{
    github::{PullRequestAutoMergeStatus, PullRequestMergeStatus},
    repository::TitleRewriteConfig,
};
use chrono::{DateTime, Utc};
use std::borrow::Cow;

mod github;
mod gitlab;
mod json;
pub(super) use github::pull_request_review_state;
#[cfg(test)]
pub(super) use github::{pull_request_has_reviewers, pull_request_reviewers};
pub(super) use json::render_stack_status_json;

/// One checkout's status, including the local aliases available in that checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GlobalStackStatusEntry {
    pub(super) key: Option<String>,
    pub(super) root: PathBuf,
    pub(super) display_root: String,
    pub(super) repository: Option<GitHubRepository>,
    pub(super) result: Result<StackStatusReport, String>,
    pub(super) local_aliases: BTreeMap<String, String>,
}

impl GlobalStackStatusEntry {
    /// Uses the same view for the current checkout and configured repositories.
    pub(super) fn current(root: PathBuf, report: StackStatusReport) -> Self {
        Self {
            key: None,
            display_root: root.display().to_string(),
            root,
            repository: None,
            result: Ok(report),
            local_aliases: BTreeMap::new(),
        }
    }
}

/// Provider adapters produce one report. Only the versioned JSON projection keeps the source shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackStatusReport {
    pub(super) kind: RequestKind,
    pub(super) repository: RequestRepository,
    pub(super) trunk: Option<RemoteStatusReport>,
    pub(super) rows: Vec<domain::OrderedStackRequest<StackStatusRow>>,
    pub(super) wait_threshold_seconds: Option<u64>,
    pub(super) local_context: bool,
    legacy: LegacyStackStatus,
}

impl StackStatusReport {
    /// Filters before inferring edges, so excluded drafts can't attach unrelated requests.
    pub(super) fn open_requests(
        kind: RequestKind,
        repository: RequestRepository,
        rows: Vec<StackStatusRow>,
    ) -> Self {
        let rows = rows
            .into_iter()
            .filter(|row| row.lifecycle == RequestLifecycle::Open && row.request.is_some())
            .collect();
        let rows = order_rows(rows);
        Self {
            kind,
            repository,
            rows,
            trunk: None,
            wait_threshold_seconds: None,
            local_context: false,
            legacy: LegacyStackStatus::OpenRequests,
        }
    }

    /// Prepares display titles once per load without changing the request facts used by JSON and actions.
    pub(super) fn with_title_rewrites(mut self, rules: &[TitleRewriteConfig]) -> Self {
        let rules = rules
            .iter()
            .filter_map(|rule| {
                regex::Regex::new(&rule.pattern)
                    .ok()
                    .map(|pattern| (pattern, rule.replace.as_str()))
            })
            .collect::<Vec<_>>();
        if !rules.is_empty() {
            for row in &mut self.rows {
                let row = &mut row.value;
                let title = rules.iter().fold(
                    Cow::Borrowed(row.title.as_str()),
                    |title, (pattern, replacement)| match pattern.replace(&title, *replacement) {
                        Cow::Borrowed(_) => title,
                        Cow::Owned(rewritten) => Cow::Owned(rewritten),
                    },
                );
                if let Cow::Owned(title) = title {
                    row.display_title = Some(title);
                }
            }
        }
        self
    }

    pub(super) fn status_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.value.request.is_some())
            .count()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LegacyStackStatus {
    GitHub(Box<PullRequestStackStatusReport>),
    GitLab(GitLabStackStatusReport),
    OpenRequests,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestKind {
    Pull,
    Merge,
}

impl RequestKind {
    pub(super) fn heading(self) -> &'static str {
        match self {
            Self::Pull => "PR",
            Self::Merge => "MR",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RequestLifecycle {
    #[default]
    Unknown,
    Open,
    Draft,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::commands) enum RequestReviewState {
    Approved,
    Partial,
    ChangesRequested,
    Commented,
    Waiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::commands) enum ReviewerTokenState {
    Requested,
    ChangesRequested,
    Commented,
    Addressed,
    Approved,
    ApprovedWithComments,
    MergedApproved,
}

/// Distinguishes review lag from a creation date that cannot establish it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StackRequestAge {
    ReviewWait(DateTime<Utc>),
    SinceOpened(DateTime<Utc>),
}

/// One row's facts, without terminal formatting or a choice of audience.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct StackStatusRow {
    pub(super) title: String,
    pub(super) display_title: Option<String>,
    pub(super) branch: String,
    pub(super) request: Option<StackRequestLink>,
    pub(super) lifecycle: RequestLifecycle,
    pub(super) check: Option<PullRequestCheckStatus>,
    pub(super) review: Option<RequestReviewState>,
    pub(super) mergeability: Option<PullRequestMergeStatus>,
    pub(super) auto_merge: PullRequestAutoMergeStatus,
    pub(super) labels: Vec<PullRequestLabel>,
    pub(super) author: Option<StackPerson>,
    pub(super) reviewers: Vec<StackReviewer>,
    pub(super) age: Option<StackRequestAge>,
    pub(super) parent_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackRequestLink {
    pub(super) number: u64,
    pub(super) url: String,
    pub(super) target_branch: String,
    pub(super) source_branch: String,
    pub(super) head_oid: Option<String>,
    pub(super) same_repository: bool,
    // Preserve the provider's original labels in the version 1 all-author JSON output.
    pub(super) source_statuses: OpenRequestStatusLabels,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct OpenRequestStatusLabels {
    pub(super) check: Option<String>,
    pub(super) review: Option<String>,
    pub(super) merge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackPerson {
    pub(super) login: String,
    pub(super) display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackReviewer {
    pub(super) person: StackPerson,
    pub(super) state: ReviewerTokenState,
}

pub(super) fn order_rows(
    rows: Vec<StackStatusRow>,
) -> Vec<domain::OrderedStackRequest<StackStatusRow>> {
    domain::order_stack_requests(rows, |row| domain::StackOrderFacts {
        branch: &row.branch,
        parent_branch: row.parent_branch.as_deref(),
        number: row.request.as_ref().map(|request| request.number),
        same_repository: row
            .request
            .as_ref()
            .is_none_or(|request| request.same_repository),
        draft: row.lifecycle == RequestLifecycle::Draft,
        title: &row.title,
    })
}
