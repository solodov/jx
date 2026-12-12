use std::collections::BTreeSet;

use futures::{stream, StreamExt, TryStreamExt};
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};

use super::{
    project_merge_requests_url, GitLabClient, GitLabError, GitLabStackStatusApi, GitLabUser,
    API_HOST, MERGE_REQUESTS_PER_PAGE,
};
use crate::{
    github::{
        PullRequestCheckStatus, PullRequestMergeStatus, PullRequestReviewStatus,
        PullRequestStatusRecord, ReviewerSelection,
    },
    repository::RequestRepository,
};

const REVIEW_DETAIL_CONCURRENCY: usize = 6;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct GitLabReviewInbox {
    pub(crate) viewer: GitLabReviewViewer,
    pub(crate) requests: Vec<GitLabIncomingReview>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct GitLabReviewViewer {
    pub(crate) id: u64,
    pub(crate) username: String,
    pub(crate) name: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct GitLabIncomingReview {
    pub(crate) repository: RequestRepository,
    pub(crate) status: PullRequestStatusRecord,
    pub(crate) author_name: Option<String>,
    pub(crate) requested_at: Option<String>,
}

impl GitLabClient {
    /// Lists the viewer's incoming review assignments and verifies their individual review state.
    pub(crate) async fn incoming_review_inbox(&self) -> Result<GitLabReviewInbox, GitLabError> {
        let user_url =
            Url::parse(&format!("https://{API_HOST}/api/v4/user")).expect("valid GitLab URL");
        let viewer: GitLabReviewViewer = self
            .send(self.request(Method::GET, user_url))
            .await?
            .json()
            .await?;
        let candidates = self.incoming_review_candidates().await?;
        let requests = stream::iter(
            candidates
                .iter()
                .map(|candidate| self.incoming_review(candidate, &viewer)),
        )
        .buffer_unordered(REVIEW_DETAIL_CONCURRENCY)
        .try_filter_map(|request| async move { Ok(request) })
        .try_collect()
        .await?;
        Ok(GitLabReviewInbox { viewer, requests })
    }

    async fn incoming_review_candidates(&self) -> Result<Vec<ReviewCandidate>, GitLabError> {
        let mut candidates = Vec::new();
        let mut seen = BTreeSet::new();
        for page in 1.. {
            let response = self
                .send(self.request(Method::GET, candidate_url(page)))
                .await?;
            let batch: Vec<ReviewCandidate> = response.json().await?;
            let last_page = batch.len() < MERGE_REQUESTS_PER_PAGE;
            let before = seen.len();
            for candidate in batch {
                if seen.insert((candidate.project_id, candidate.iid)) {
                    candidates.push(candidate);
                }
            }
            if last_page {
                return Ok(candidates);
            }
            if seen.len() == before {
                return Err(GitLabError::OpenRequestPagination(
                    "review assignments repeated a page",
                ));
            }
        }
        unreachable!("page sequence is unbounded")
    }

    async fn incoming_review(
        &self,
        candidate: &ReviewCandidate,
        viewer: &GitLabReviewViewer,
    ) -> Result<Option<GitLabIncomingReview>, GitLabError> {
        let repository = candidate.repository()?;
        let project = candidate.project_id.to_string();
        let mut reviewers_url = project_merge_requests_url(&project);
        reviewers_url
            .path_segments_mut()
            .expect("valid project URL")
            .extend([&candidate.iid.to_string(), "reviewers"]);
        let reviewers: Vec<ReviewAssignment> =
            match self.send(self.request(Method::GET, reviewers_url)).await {
                Ok(response) => response.json().await?,
                Err(GitLabError::UnexpectedStatus(StatusCode::NOT_FOUND)) => return Ok(None),
                Err(error) => return Err(error),
            };
        let Some(assignment) = incoming_assignment(&reviewers, viewer.id) else {
            return Ok(None);
        };
        let Some(detail) = self.merge_request_status(&project, candidate.iid).await? else {
            return Ok(None);
        };
        let mr = detail.merge_request;
        if mr.target_project_id != candidate.project_id || mr.iid != candidate.iid {
            return Err(GitLabError::ReviewInbox(
                "request identity changed while loading details",
            ));
        }
        let author = detail.author.unwrap_or_else(|| candidate.author.clone());
        if mr.state != "opened" || author.username.eq_ignore_ascii_case(&viewer.username) {
            return Ok(None);
        }
        let check_status = detail
            .head_pipeline
            .as_ref()
            .map(|pipeline| pipeline_check_status(&pipeline.status))
            .unwrap_or(PullRequestCheckStatus::Unknown);
        let status = PullRequestStatusRecord {
            number: mr.iid,
            title: super::merge_request_title(&mr.title, false),
            url: Some(repository.request_url(mr.iid)),
            created_at: detail.created_at,
            head_branch: mr.source_branch,
            base_branch: mr.target_branch,
            default_branch: None,
            author: Some(author.username),
            assignees: Vec::new(),
            draft: mr.draft,
            merged: false,
            closed: false,
            merged_at: None,
            closed_at: None,
            check_status,
            checks: Vec::new(),
            merge_status: match detail.detailed_merge_status.as_deref() {
                Some("mergeable") => PullRequestMergeStatus::Mergeable,
                Some("conflict") => PullRequestMergeStatus::Conflicting,
                _ => PullRequestMergeStatus::Unknown,
            },
            review_status: PullRequestReviewStatus::ReviewRequested,
            review_refresh_key: None,
            auto_merge_status: Default::default(),
            requested_reviewers: ReviewerSelection::new(
                [viewer.username.as_str()],
                std::iter::empty::<&str>(),
            ),
            suggested_reviewers: Vec::new(),
            approved_reviewers: Vec::new(),
            changes_requested_reviewers: Vec::new(),
            commented_reviewers: Vec::new(),
            addressed_reviewers: Vec::new(),
            reviewer_responses: Vec::new(),
            reviewer_mentions: Vec::new(),
            dismissed_reviewers: Vec::new(),
            review_activity: Vec::new(),
            timeline_events: Vec::new(),
            labels: Vec::new(),
            latest_commit_oid: detail.sha,
        };
        Ok(Some(GitLabIncomingReview {
            repository,
            status,
            author_name: author.name,
            requested_at: assignment.created_at.clone(),
        }))
    }
}

fn candidate_url(page: usize) -> Url {
    let mut url =
        Url::parse(&format!("https://{API_HOST}/api/v4/merge_requests")).expect("valid GitLab URL");
    url.query_pairs_mut()
        .append_pair("scope", "reviews_for_me")
        .append_pair("state", "opened")
        .append_pair("order_by", "created_at")
        .append_pair("sort", "asc")
        .append_pair("per_page", &MERGE_REQUESTS_PER_PAGE.to_string())
        .append_pair("page", &page.to_string());
    url
}

#[derive(Deserialize)]
struct ReviewCandidate {
    project_id: u64,
    iid: u64,
    web_url: String,
    author: GitLabUser,
}

impl ReviewCandidate {
    fn repository(&self) -> Result<RequestRepository, GitLabError> {
        let prefix = format!("https://{API_HOST}/");
        let suffix = format!("/-/merge_requests/{}", self.iid);
        let slug = self
            .web_url
            .strip_prefix(&prefix)
            .and_then(|path| path.strip_suffix(&suffix))
            .filter(|slug| {
                slug.split('/').count() >= 2
                    && slug.split('/').all(|part| {
                        !matches!(part, "" | "." | "..")
                            && part.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                            })
                    })
            })
            .ok_or(GitLabError::ReviewInbox("invalid merge request URL"))?;
        Ok(RequestRepository {
            host: API_HOST.to_owned(),
            slug: slug.to_owned(),
        })
    }
}

#[derive(Deserialize)]
struct ReviewAssignment {
    user: ReviewAssignee,
    state: String,
    created_at: Option<String>,
}

#[derive(Deserialize)]
struct ReviewAssignee {
    id: u64,
}

fn incoming_assignment(
    assignments: &[ReviewAssignment],
    viewer_id: u64,
) -> Option<&ReviewAssignment> {
    assignments.iter().find(|assignment| {
        assignment.user.id == viewer_id
            && matches!(assignment.state.as_str(), "unreviewed" | "review_started")
    })
}

fn pipeline_check_status(status: &str) -> PullRequestCheckStatus {
    match status {
        "success" => PullRequestCheckStatus::Passing,
        "failed" | "canceled" => PullRequestCheckStatus::Failing,
        "pending"
        | "running"
        | "created"
        | "preparing"
        | "waiting_for_resource"
        | "scheduled"
        | "manual" => PullRequestCheckStatus::Pending,
        _ => PullRequestCheckStatus::Unknown,
    }
}

#[cfg(test)]
#[path = "tests/review_inbox.rs"]
mod tests;
