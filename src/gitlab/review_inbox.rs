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
    #[serde(default)]
    pub(crate) unclaimed: bool,
}

impl GitLabClient {
    /// Loads assigned reviews and unclaimed requests from explicitly enabled projects.
    pub(crate) async fn incoming_review_inbox(
        &self,
        unassigned_projects: &[String],
    ) -> Result<GitLabReviewInbox, GitLabError> {
        let user_url =
            Url::parse(&format!("https://{API_HOST}/api/v4/user")).expect("valid GitLab URL");
        let viewer: GitLabReviewViewer = self
            .send(self.request(Method::GET, user_url))
            .await?
            .json()
            .await?;
        let mut candidates = self.incoming_review_candidates(None).await?;
        let project_candidates = stream::iter(
            unassigned_projects
                .iter()
                .map(|project| self.incoming_review_candidates(Some(project))),
        )
        .buffer_unordered(REVIEW_DETAIL_CONCURRENCY)
        .try_collect::<Vec<_>>()
        .await?;
        let mut seen = candidates
            .iter()
            .map(ReviewCandidate::key)
            .collect::<BTreeSet<_>>();
        candidates.extend(
            project_candidates
                .into_iter()
                .flatten()
                .filter(|candidate| seen.insert(candidate.key())),
        );
        let requests = stream::iter(
            candidates
                .iter()
                .map(|candidate| self.incoming_review(candidate, &viewer, unassigned_projects)),
        )
        .buffer_unordered(REVIEW_DETAIL_CONCURRENCY)
        .try_filter_map(|request| async move { Ok(request) })
        .try_collect()
        .await?;
        Ok(GitLabReviewInbox { viewer, requests })
    }

    /// Lists one candidate source, guarding against repeated pages.
    async fn incoming_review_candidates(
        &self,
        project: Option<&str>,
    ) -> Result<Vec<ReviewCandidate>, GitLabError> {
        let mut candidates = Vec::new();
        let mut seen = BTreeSet::new();
        for page in 1.. {
            let response = self
                .send(self.request(Method::GET, candidate_url(project, page)))
                .await?;
            let batch: Vec<ReviewCandidate> = response.json().await?;
            let last_page = batch.len() < MERGE_REQUESTS_PER_PAGE;
            let before = seen.len();
            for candidate in batch {
                if seen.insert(candidate.key()) {
                    candidates.push(candidate);
                }
            }
            if last_page {
                return Ok(candidates);
            }
            if seen.len() == before {
                return Err(GitLabError::OpenRequestPagination(
                    "review candidates repeated a page",
                ));
            }
        }
        unreachable!("page sequence is unbounded")
    }

    /// Rechecks the reviewer list and readiness before admitting a candidate.
    async fn incoming_review(
        &self,
        candidate: &ReviewCandidate,
        viewer: &GitLabReviewViewer,
        unassigned_projects: &[String],
    ) -> Result<Option<GitLabIncomingReview>, GitLabError> {
        let repository = candidate.repository()?;
        let target_project_id = candidate.key().0;
        let project = target_project_id.to_string();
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
        let Some(membership) = review_membership(
            &reviewers,
            viewer.id,
            unassigned_projects.contains(&repository.slug),
        ) else {
            return Ok(None);
        };
        let unclaimed = matches!(membership, ReviewMembership::Unclaimed);
        let Some(detail) = self.merge_request_status(&project, candidate.iid).await? else {
            return Ok(None);
        };
        let mr = detail.merge_request;
        if mr.target_project_id != target_project_id || mr.iid != candidate.iid {
            return Err(GitLabError::ReviewInbox(
                "request identity changed while loading details",
            ));
        }
        let author = detail.author.unwrap_or_else(|| candidate.author.clone());
        if mr.state != "opened"
            || author.username.eq_ignore_ascii_case(&viewer.username)
            || (unclaimed && mr.draft)
        {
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
            review_status: if unclaimed {
                PullRequestReviewStatus::NotReviewed
            } else {
                PullRequestReviewStatus::ReviewRequested
            },
            review_refresh_key: None,
            auto_merge_status: Default::default(),
            requested_reviewers: if unclaimed {
                ReviewerSelection::default()
            } else {
                ReviewerSelection::new([viewer.username.as_str()], std::iter::empty::<&str>())
            },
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
            requested_at: match membership {
                ReviewMembership::Assigned(assignment) => assignment.created_at.clone(),
                ReviewMembership::Unclaimed => None,
            },
            unclaimed,
        }))
    }
}

fn candidate_url(project: Option<&str>, page: usize) -> Url {
    let mut url = match project {
        Some(project) => project_merge_requests_url(project),
        None => Url::parse(&format!("https://{API_HOST}/api/v4/merge_requests"))
            .expect("valid GitLab URL"),
    };
    if project.is_some() {
        url.query_pairs_mut()
            .append_pair("scope", "all")
            .append_pair("reviewer_id", "None")
            .append_pair("draft", "false");
    } else {
        url.query_pairs_mut().append_pair("scope", "reviews_for_me");
    }
    url.query_pairs_mut()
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
    target_project_id: Option<u64>,
    iid: u64,
    web_url: String,
    author: GitLabUser,
}

impl ReviewCandidate {
    fn key(&self) -> (u64, u64) {
        (self.target_project_id.unwrap_or(self.project_id), self.iid)
    }

    fn repository(&self) -> Result<RequestRepository, GitLabError> {
        let prefix = format!("https://{API_HOST}/");
        let suffix = format!("/-/merge_requests/{}", self.iid);
        let slug = self
            .web_url
            .strip_prefix(&prefix)
            .and_then(|path| path.strip_suffix(&suffix))
            .filter(|slug| is_review_project_slug(slug))
            .ok_or(GitLabError::ReviewInbox("invalid merge request URL"))?;
        Ok(RequestRepository {
            host: API_HOST.to_owned(),
            slug: slug.to_owned(),
        })
    }
}

/// Recognizes literal target projects, not repo globs or GitLab URLs.
pub(crate) fn is_review_project_slug(slug: &str) -> bool {
    slug.contains('/')
        && slug.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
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

enum ReviewMembership<'a> {
    Assigned(&'a ReviewAssignment),
    Unclaimed,
}

/// An MR is claimable only when the live reviewer list is empty.
fn review_membership(
    assignments: &[ReviewAssignment],
    viewer_id: u64,
    include_unassigned: bool,
) -> Option<ReviewMembership<'_>> {
    if assignments.is_empty() && include_unassigned {
        Some(ReviewMembership::Unclaimed)
    } else {
        incoming_assignment(assignments, viewer_id).map(ReviewMembership::Assigned)
    }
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
