//! Pull-request association, review evidence, and check logs through Octocrab.

use std::fmt::Write as _;

use http_body_util::BodyExt as _;
use octocrab::commits::PullRequestTarget;
use reqwest::Url;

use super::*;
use crate::{domain::*, repository::RequestRepository};

impl OctocrabGitHubClient {
    /// Loads the associated PR and reads review and CI feedback for its current head.
    pub(crate) async fn request_feedback(
        &self,
        repo: &GitHubRepository,
        sha: &str,
    ) -> Result<RequestFeedback, String> {
        let operation = "find pull requests for commit";
        let mut page = self
            .crab
            .commits(&repo.owner, &repo.name)
            .associated_pull_requests(PullRequestTarget::Sha(sha.to_owned()))
            .per_page(100u8)
            .send()
            .await
            .map_err(|error| {
                if api_not_found(&error) {
                    format!("GitHub could not find {sha} in {}. Check that the commit is published and the repository is accessible.", repo.slug())
                } else {
                    api_error(operation, error).to_string()
                }
            })?;
        let mut targets = Vec::new();
        loop {
            targets.extend(page.items.into_iter().map(|pull| FeedbackTarget {
                repository: pull.base.repo.and_then(|repo| repo.full_name).map_or_else(
                    || repo.clone().into(),
                    |slug| RequestRepository {
                        host: "github.com".to_owned(),
                        slug,
                    },
                ),
                number: pull.number,
                head_sha: pull.head.sha,
            }));
            let Some(next) = self
                .crab
                .get_page::<models::pulls::PullRequest>(&page.next)
                .await
                .map_err(|error| api_error(operation, error).to_string())?
            else {
                break;
            };
            page = next;
        }
        let mut target = FeedbackTarget::select(targets, sha)?;
        let target_repo = GitHubRepository::parse(&target.repository.https_url())
            .map_err(|_| format!("Invalid GitHub repository: {}", target.repository.slug))?;
        let pull = self
            .crab
            .pulls(&target_repo.owner, &target_repo.name)
            .get(target.number)
            .await
            .map_err(|error| api_error("load pull request head", error).to_string())?;
        target.head_sha = pull.head.sha;
        let mut report = RequestFeedback::new(target);
        let (checks, review) = tokio::join!(
            self.github_check_feedback(&target_repo, &report.target.head_sha),
            self.github_review_feedback(&target_repo, report.target.number)
        );
        let (pipeline, warnings) = checks;
        report.pipelines.push(pipeline);
        report.warnings.extend(warnings);
        match review {
            Ok((review, warnings)) => {
                report.review = Some(review);
                report.warnings.extend(warnings);
            }
            Err(error) => report.warnings.push(error.to_string()),
        }
        Ok(report)
    }

    async fn github_check_feedback(
        &self,
        repo: &GitHubRepository,
        sha: &str,
    ) -> (FeedbackPipeline, Vec<String>) {
        let slug = repo.slug();
        let (checks, statuses) = tokio::join!(
            self.feedback_commit_pages::<CheckPage>(&slug, sha, "check-runs", "load check runs"),
            self.feedback_commit_pages::<StatusPage>(&slug, sha, "status", "load commit statuses"),
        );
        let mut jobs = Vec::new();
        let mut warnings = Vec::new();
        let mut states = Vec::new();
        let mut logs_left = MAX_FEEDBACK_LOGS;
        match checks {
            Ok(checks) => {
                for check in checks {
                    let state = check_state(check.conclusion.as_deref().unwrap_or(&check.status));
                    states.push(state);
                    if state == CheckState::Failed {
                        let action = check
                            .details_url
                            .as_deref()
                            .and_then(|url| actions_job_id(url, &slug));
                        let log = if let Some(job) = action.filter(|_| logs_left > 0) {
                            logs_left -= 1;
                            match self.github_job_trace(&slug, job).await {
                                Ok(log) => Some(log),
                                Err(error) => {
                                    warnings.push(error.to_string());
                                    None
                                }
                            }
                        } else {
                            None
                        };
                        let url = check.details_url.clone().or(check.html_url.clone());
                        let log_unavailable = log.is_none();
                        let evidence = log.or_else(|| check.summary());
                        jobs.push(FeedbackJob {
                            name: check.name,
                            display_name: None,
                            url,
                            evidence,
                            log_unavailable,
                        });
                    }
                }
            }
            Err(error) => warnings.push(error.to_string()),
        }
        match statuses {
            Ok(statuses) => {
                for status in statuses {
                    let state = check_state(&status.state);
                    states.push(state);
                    if state == CheckState::Failed {
                        let evidence = status
                            .description
                            .filter(|description| !description.is_empty())
                            .map(|description| {
                                FeedbackEvidence::text(
                                    format!("status-{}.txt", status.id),
                                    description,
                                )
                            });
                        jobs.push(FeedbackJob {
                            name: status.context,
                            display_name: None,
                            url: status.target_url,
                            evidence,
                            log_unavailable: true,
                        });
                    }
                }
            }
            Err(error) => warnings.push(error.to_string()),
        }
        let status = if states.contains(&CheckState::Failed) {
            "failed"
        } else if !warnings.is_empty() {
            "incomplete"
        } else if states.contains(&CheckState::Pending) {
            "pending"
        } else if states.contains(&CheckState::Canceled) {
            "canceled"
        } else if states.is_empty() {
            "not reported"
        } else {
            "passed"
        };
        (
            FeedbackPipeline {
                kind: FeedbackPipelineKind::CommitChecks,
                url: format!("{}/commit/{sha}/checks", repo.https_url()),
                sha: sha.to_owned(),
                status: status.to_owned(),
                jobs,
            },
            warnings,
        )
    }

    /// Reads the bounded trace from the configured GitHub client, not from a check's details URL.
    async fn github_job_trace(
        &self,
        slug: &str,
        job: u64,
    ) -> Result<FeedbackEvidence, GitHubError> {
        let operation = "download GitHub Actions job log";
        let response = self
            .crab
            ._get(format!("/repos/{slug}/actions/jobs/{job}/logs"))
            .await
            .map_err(|error| api_error(operation, error))?;
        let response = self
            .crab
            .follow_location_to_data(response)
            .await
            .map_err(|error| api_error(operation, error))?;
        if !response.status().is_success() {
            return Err(GitHubError::ApiResponse {
                operation,
                status: response.status().as_u16(),
                message: format!("Log for job {job} is unavailable"),
            });
        }
        let mut body = response.into_body();
        let mut evidence = FeedbackEvidence::new(format!("job-{job}.log"));
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|error| api_error(operation, error))?;
            if let Some(chunk) = frame.data_ref() {
                if !evidence.append(chunk) {
                    break;
                }
            }
        }
        Ok(evidence)
    }

    async fn feedback_commit_pages<P: CommitPage>(
        &self,
        slug: &str,
        sha: &str,
        endpoint: &str,
        operation: &'static str,
    ) -> Result<Vec<P::Item>, GitHubError> {
        let mut items = Vec::new();
        for page in 1.. {
            let batch: P = self
                .crab
                .get(
                    format!("/repos/{slug}/commits/{sha}/{endpoint}?per_page=100&page={page}"),
                    None::<&()>,
                )
                .await
                .map_err(|error| api_error(operation, error))?;
            let batch = batch.into_items();
            let done = batch.len() < 100;
            items.extend(batch);
            if done {
                break;
            }
        }
        Ok(items)
    }

    async fn github_review_feedback(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<(FeedbackReview, Vec<String>), GitHubError> {
        let operation = "load pull request review feedback";
        let mut cursor = None;
        let mut unresolved_threads = 0;
        let mut changes_requested = 0;
        let mut warnings = Vec::new();
        let mut text = String::new();
        loop {
            let data: ReviewData = self.graphql(REVIEW_FEEDBACK_QUERY, serde_json::json!({"owner": repo.owner, "name": repo.name, "number": number, "cursor": cursor, "firstPage": cursor.is_none()}), operation).await?;
            let pull = data
                .repository
                .and_then(|repo| repo.pull_request)
                .ok_or_else(|| GitHubError::GraphQl {
                    operation,
                    message: "Pull request not found".to_owned(),
                })?;
            if let Some(reviews) = pull.latest_opinionated_reviews {
                if reviews.page_info.has_next_page {
                    warnings.push("Not all submitted GitHub reviews were loaded".to_owned());
                }
                for review in reviews
                    .nodes
                    .into_iter()
                    .flatten()
                    .filter(|review| review.state == "CHANGES_REQUESTED")
                {
                    changes_requested += 1;
                    let _ = writeln!(
                        text,
                        "## Changes requested\n\n{}\n\n{}\n",
                        review.url, review.body
                    );
                }
            }
            for thread in pull
                .review_threads
                .nodes
                .into_iter()
                .flatten()
                .filter(|thread| !thread.is_resolved)
            {
                unresolved_threads += 1;
                let _ = writeln!(text, "## Unresolved thread: {}\n", thread.path);
                for comment in thread.comments.nodes.into_iter().flatten() {
                    let _ = writeln!(text, "{}\n\n{}\n", comment.url, comment.body);
                }
                if thread.comments.page_info.has_next_page {
                    warnings
                        .push("Not all replies to a GitHub review thread were loaded".to_owned());
                }
            }
            if !pull.review_threads.page_info.has_next_page {
                break;
            }
            let next = pull.review_threads.page_info.end_cursor;
            if next.is_none() || next == cursor {
                warnings.push("Could not load all GitHub review threads".to_owned());
                break;
            }
            cursor = next;
        }
        let evidence =
            (!text.is_empty()).then(|| FeedbackEvidence::text("review.md".to_owned(), text));
        Ok((
            FeedbackReview {
                unresolved_threads,
                changes_requested,
                evidence,
            },
            warnings,
        ))
    }
}

fn actions_job_id(url: &str, slug: &str) -> Option<u64> {
    let url = Url::parse(url).ok()?;
    if url.scheme() != "https" || url.host_str()? != "github.com" {
        return None;
    }
    let parts: Vec<_> = url.path_segments()?.collect();
    let [owner, repo, "actions", "runs", run, "job", job] = parts.as_slice() else {
        return None;
    };
    let _ = run.parse::<u64>().ok()?;
    slug.eq_ignore_ascii_case(&format!("{owner}/{repo}"))
        .then(|| job.parse().ok())
        .flatten()
}

#[derive(Clone, Copy, PartialEq)]
enum CheckState {
    Passed,
    Pending,
    Failed,
    Canceled,
}

fn check_state(state: &str) -> CheckState {
    match state {
        "failure" | "error" | "timed_out" | "action_required" | "startup_failure" | "stale" => {
            CheckState::Failed
        }
        "success" | "neutral" | "skipped" => CheckState::Passed,
        "cancelled" => CheckState::Canceled,
        _ => CheckState::Pending,
    }
}

trait CommitPage: for<'de> Deserialize<'de> {
    type Item;
    fn into_items(self) -> Vec<Self::Item>;
}

#[derive(Deserialize)]
struct CheckPage {
    check_runs: Vec<Check>,
}
impl CommitPage for CheckPage {
    type Item = Check;
    fn into_items(self) -> Vec<Check> {
        self.check_runs
    }
}

#[derive(Deserialize)]
struct Check {
    id: u64,
    name: String,
    status: String,
    conclusion: Option<String>,
    details_url: Option<String>,
    html_url: Option<String>,
    output: CheckOutput,
}

impl Check {
    fn summary(&self) -> Option<FeedbackEvidence> {
        let text = [&self.output.title, &self.output.summary, &self.output.text]
            .into_iter()
            .filter_map(Option::as_deref)
            .collect::<Vec<_>>()
            .join("\n\n");
        (!text.is_empty()).then(|| FeedbackEvidence::text(format!("check-{}.txt", self.id), text))
    }
}

#[derive(Deserialize)]
struct CheckOutput {
    title: Option<String>,
    summary: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
struct StatusPage {
    statuses: Vec<Status>,
}
impl CommitPage for StatusPage {
    type Item = Status;
    fn into_items(self) -> Vec<Status> {
        self.statuses
    }
}

#[derive(Deserialize)]
struct Status {
    id: u64,
    context: String,
    state: String,
    target_url: Option<String>,
    description: Option<String>,
}

const REVIEW_FEEDBACK_QUERY: &str = r#"
query($owner: String!, $name: String!, $number: Int!, $cursor: String, $firstPage: Boolean!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      latestOpinionatedReviews(first: 100) @include(if: $firstPage) {
        nodes { state url body }
        pageInfo { hasNextPage endCursor }
      }
      reviewThreads(first: 50, after: $cursor) {
        nodes {
          isResolved
          path
          comments(first: 20) {
            nodes { url body }
            pageInfo { hasNextPage endCursor }
          }
        }
        pageInfo { hasNextPage endCursor }
      }
    }
  }
}
"#;

#[derive(Deserialize)]
struct ReviewData {
    repository: Option<ReviewRepository>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewRepository {
    pull_request: Option<ReviewPullRequest>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewPullRequest {
    review_threads: ReviewConnection<ReviewThread>,
    latest_opinionated_reviews: Option<ReviewConnection<SubmittedReview>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewConnection<T> {
    nodes: Vec<Option<T>>,
    page_info: ReviewPageInfo,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewPageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewThread {
    path: String,
    is_resolved: bool,
    comments: ReviewConnection<ReviewComment>,
}
#[derive(Deserialize)]
struct ReviewComment {
    url: String,
    body: String,
}
#[derive(Deserialize)]
struct SubmittedReview {
    state: String,
    url: String,
    body: String,
}

#[cfg(test)]
#[path = "tests/feedback.rs"]
mod tests;
