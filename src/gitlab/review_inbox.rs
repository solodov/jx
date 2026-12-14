use std::collections::{BTreeMap, BTreeSet};

use futures::{future, stream, StreamExt, TryStreamExt};
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};

use super::{
    open_requests::{DETAIL_BATCH_CONCURRENCY, OPEN_REQUEST_DETAIL_BATCH_SIZE},
    project_merge_requests_url, GitLabClient, GitLabError, GitLabOpenRequest, GitLabPipeline,
    GitLabStackStatusApi, GitLabUser, OpenRequestDetailCoverage, API_HOST, MERGE_REQUESTS_PER_PAGE,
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
        let (assigned, unclaimed) = future::try_join(
            self.assigned_reviews(&viewer),
            self.unclaimed_reviews(&viewer, unassigned_projects),
        )
        .await?;
        let requests = combine_reviews(assigned, unclaimed);
        Ok(GitLabReviewInbox { viewer, requests })
    }

    /// Keeps the personal listing and per-reviewer lifecycle details on the REST path.
    async fn assigned_reviews(
        &self,
        viewer: &GitLabReviewViewer,
    ) -> Result<Vec<GitLabIncomingReview>, GitLabError> {
        let candidates = self.incoming_review_candidates(None).await?;
        stream::iter(
            candidates
                .iter()
                .map(|candidate| self.assigned_review(candidate, viewer)),
        )
        .buffer_unordered(REVIEW_DETAIL_CONCURRENCY)
        .try_filter_map(|request| async move { Ok(request) })
        .try_collect()
        .await
    }

    /// Lists candidates only in opted-in projects, then enriches them with shared detail batches.
    async fn unclaimed_reviews(
        &self,
        viewer: &GitLabReviewViewer,
        projects: &[String],
    ) -> Result<Vec<GitLabIncomingReview>, GitLabError> {
        let by_project = stream::iter(projects.iter().map(|project| async move {
            let candidates = self.incoming_review_candidates(Some(project)).await?;
            let mut eligible = Vec::new();
            for candidate in candidates {
                if candidate.repository()?.slug != *project {
                    return Err(GitLabError::ReviewInbox(
                        "candidate belongs to a different project",
                    ));
                }
                if !candidate
                    .author
                    .username
                    .eq_ignore_ascii_case(&viewer.username)
                {
                    eligible.push(candidate);
                }
            }
            Ok((project.as_str(), eligible))
        }))
        .buffer_unordered(DETAIL_BATCH_CONCURRENCY)
        .try_collect::<Vec<_>>()
        .await?;
        load_unclaimed_batches(&by_project, viewer, async |project, iids| {
            self.open_request_details(project, iids, OpenRequestDetailCoverage::Available)
                .await
        })
        .await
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

    /// Keeps an assigned review only while the viewer still has work to do on an open MR.
    async fn assigned_review(
        &self,
        candidate: &ReviewCandidate,
        viewer: &GitLabReviewViewer,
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
        let Some(assignment) = incoming_assignment(&reviewers, viewer.id) else {
            return Ok(None);
        };
        let Some(detail) = self.merge_request_status(&project, candidate.iid).await? else {
            return Ok(None);
        };
        let mr = detail.merge_request;
        if mr.target_project_id != target_project_id || mr.iid != candidate.iid {
            return Err(GitLabError::ReviewInbox(
                "request identity changed while loading details",
            ));
        }
        if mr.state != "opened" {
            return Ok(None);
        }
        let details = ReviewDetails {
            iid: mr.iid,
            title: mr.title,
            source_branch: mr.source_branch,
            target_branch: mr.target_branch,
            draft: mr.draft,
            author: detail.author.unwrap_or_else(|| candidate.author.clone()),
            created_at: detail.created_at,
            head_pipeline: detail.head_pipeline,
            merge_status: detail.detailed_merge_status,
            head_oid: detail.sha,
        };
        Ok(details.into_review(repository, viewer, Some(assignment)))
    }
}

/// Gives assigned rows priority if the two listings overlap during a pickup.
fn combine_reviews(
    assigned: Vec<GitLabIncomingReview>,
    unclaimed: Vec<GitLabIncomingReview>,
) -> Vec<GitLabIncomingReview> {
    let mut seen = BTreeSet::new();
    assigned
        .into_iter()
        .chain(unclaimed)
        .filter(|row| seen.insert((row.repository.slug.clone(), row.status.number)))
        .collect()
}

/// Loads only discovered IIDs, sharing the detail query and concurrency limit with the survey.
async fn load_unclaimed_batches(
    projects: &[(&str, Vec<ReviewCandidate>)],
    viewer: &GitLabReviewViewer,
    fetch_details: impl AsyncFn(&str, &[u64]) -> Result<Vec<GitLabOpenRequest>, GitLabError>,
) -> Result<Vec<GitLabIncomingReview>, GitLabError> {
    let batches = projects.iter().flat_map(|(project, candidates)| {
        candidates
            .chunks(OPEN_REQUEST_DETAIL_BATCH_SIZE)
            .map(|batch| (*project, batch))
    });
    let fetch_details = &fetch_details;
    stream::iter(batches.map(|(project, batch)| async move {
        let authors: BTreeMap<_, _> = batch
            .iter()
            .map(|candidate| (candidate.iid, &candidate.author))
            .collect();
        let iids: Vec<_> = batch.iter().map(|candidate| candidate.iid).collect();
        let details = fetch_details(project, &iids).await?;
        let repository = RequestRepository {
            host: API_HOST.to_owned(),
            slug: project.to_owned(),
        };
        let mut reviews = Vec::new();
        for request in details {
            let author = authors.get(&request.iid).ok_or(GitLabError::ReviewInbox(
                "detail does not match any candidate",
            ))?;
            reviews.extend(unclaimed_review(request, &repository, viewer, author));
        }
        Ok(reviews)
    }))
    .buffer_unordered(DETAIL_BATCH_CONCURRENCY)
    .try_concat()
    .await
}

/// A missing roster is not evidence that a request is unclaimed.
fn unclaimed_review(
    request: GitLabOpenRequest,
    repository: &RequestRepository,
    viewer: &GitLabReviewViewer,
    listed_author: &GitLabUser,
) -> Option<GitLabIncomingReview> {
    if !request
        .reviewers
        .as_ref()
        .is_some_and(|reviewers| reviewers.nodes.is_empty())
    {
        return None;
    }
    let details = ReviewDetails {
        iid: request.iid,
        title: request.title,
        source_branch: request.source_branch,
        target_branch: request.target_branch,
        draft: request.draft,
        author: request.author.unwrap_or_else(|| listed_author.clone()),
        created_at: request.created_at,
        head_pipeline: request.head_pipeline,
        merge_status: request.detailed_merge_status,
        head_oid: request.diff_head_sha,
    };
    details.into_review(repository.clone(), viewer, None)
}

struct ReviewDetails {
    iid: u64,
    title: String,
    source_branch: String,
    target_branch: String,
    draft: bool,
    author: GitLabUser,
    created_at: Option<String>,
    head_pipeline: Option<GitLabPipeline>,
    merge_status: Option<String>,
    head_oid: Option<String>,
}

impl ReviewDetails {
    /// Projects REST and GraphQL details onto the same inbox row.
    fn into_review(
        self,
        repository: RequestRepository,
        viewer: &GitLabReviewViewer,
        assignment: Option<&ReviewAssignment>,
    ) -> Option<GitLabIncomingReview> {
        let unclaimed = assignment.is_none();
        if self.author.username.eq_ignore_ascii_case(&viewer.username) || (unclaimed && self.draft)
        {
            return None;
        }
        let check_status = self
            .head_pipeline
            .as_ref()
            .map(|pipeline| pipeline_check_status(&pipeline.status))
            .unwrap_or(PullRequestCheckStatus::Unknown);
        let status = PullRequestStatusRecord {
            number: self.iid,
            title: super::merge_request_title(&self.title, false),
            url: Some(repository.request_url(self.iid)),
            created_at: self.created_at,
            head_branch: self.source_branch,
            base_branch: self.target_branch,
            default_branch: None,
            author: Some(self.author.username),
            assignees: Vec::new(),
            draft: self.draft,
            merged: false,
            closed: false,
            merged_at: None,
            closed_at: None,
            check_status,
            checks: Vec::new(),
            merge_status: match self.merge_status.as_deref() {
                Some(status) if status.eq_ignore_ascii_case("mergeable") => {
                    PullRequestMergeStatus::Mergeable
                }
                Some(status) if status.eq_ignore_ascii_case("conflict") => {
                    PullRequestMergeStatus::Conflicting
                }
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
            latest_commit_oid: self.head_oid,
        };
        Some(GitLabIncomingReview {
            repository,
            status,
            author_name: self.author.name,
            requested_at: assignment.and_then(|assignment| assignment.created_at.clone()),
            unclaimed,
        })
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

/// Finds a live assignment still awaiting the viewer's review.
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
    match status.to_ascii_lowercase().as_str() {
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
