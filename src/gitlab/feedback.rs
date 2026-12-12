//! Reads MR pipelines, their failed jobs, and unresolved discussions from GitLab.com.

use std::collections::{BTreeSet, VecDeque};
use std::fmt::Write as _;

use reqwest::{Method, Url};
use serde::{de::DeserializeOwned, Deserialize};

use super::{client::project_api_url, GitLabClient, GitLabError, API_HOST};
use crate::{domain::*, repository::RequestRepository};

impl GitLabClient {
    /// Finds a request by its commit association, then collects CI and review independently.
    pub(crate) async fn request_feedback(
        &self,
        project: &str,
        sha: &str,
    ) -> Result<RequestFeedback, String> {
        let candidates: Vec<MergeRequest> = self
            .feedback_pages(feedback_url(
                project,
                &["repository", "commits", sha, "merge_requests"],
            ))
            .await
            .map_err(|error| {
                if matches!(error, GitLabError::UnexpectedStatus(reqwest::StatusCode::NOT_FOUND)) {
                    format!("GitLab could not find {sha} in {project}. Check that the commit is published and the project is accessible.")
                } else {
                    format!("Could not find the merge request: {error}")
                }
            })?;
        let mut request =
            FeedbackTarget::select(candidates.iter().map(MergeRequest::target).collect(), sha)?;
        let association = candidates
            .iter()
            .find(|candidate| {
                candidate.iid == request.number
                    && candidate.target().repository == request.repository
            })
            .expect("selected candidate came from associations");
        let project_id = association.target_project_id.to_string();
        let iid = request.number.to_string();
        let url = feedback_url(&project_id, &["merge_requests", &iid]);
        let detail: MergeRequestDetails = self
            .feedback_get(url)
            .await
            .map_err(|error| format!("Could not load the merge request: {error}"))?;
        request.head_sha = detail.sha;
        let mut report = RequestFeedback::new(request);
        let (pipelines, discussions) = tokio::join!(
            self.feedback_pages::<Pipeline>(feedback_url(
                &project_id,
                &["merge_requests", &iid, "pipelines"]
            )),
            self.feedback_pages::<Discussion>(feedback_url(
                &project_id,
                &["merge_requests", &iid, "discussions"]
            )),
        );
        let mut roots = Vec::new();
        match pipelines {
            Ok(pipelines) => {
                if let Some(commit) = pipelines
                    .into_iter()
                    .filter(|pipeline| {
                        pipeline.sha == report.target.head_sha && !pipeline.is_merge_ref()
                    })
                    .max_by_key(|pipeline| pipeline.id)
                {
                    roots.push(commit);
                }
            }
            Err(error) => report
                .warnings
                .push(format!("Could not load commit pipelines: {error}")),
        }
        if let Some(head) = detail.head_pipeline {
            if !roots.iter().any(|pipeline| pipeline.key() == head.key()) {
                roots.push(head);
            }
        }
        let mut logs_left = MAX_FEEDBACK_LOGS;
        for root in roots {
            let jobs = if root.status == "failed" {
                self.collect_failed_gitlab_jobs(&root, &mut logs_left, &mut report.warnings)
                    .await
            } else {
                Vec::new()
            };
            report.pipelines.push(FeedbackPipeline {
                kind: root.kind(),
                url: root.web_url,
                sha: root.sha,
                status: gitlab_pipeline_status(root.status),
                jobs,
            });
        }
        match discussions {
            Ok(discussions) => {
                report.review = Some(gitlab_review(
                    discussions,
                    &report.target.url(),
                    &report.target.head_sha,
                ))
            }
            Err(error) => report
                .warnings
                .push(format!("Could not load merge request discussions: {error}")),
        }
        Ok(report)
    }

    /// Follows failed trigger jobs, visiting each downstream pipeline at most once per root.
    async fn collect_failed_gitlab_jobs(
        &self,
        root: &Pipeline,
        logs_left: &mut usize,
        warnings: &mut Vec<String>,
    ) -> Vec<FeedbackJob> {
        let mut todo = VecDeque::from([root.key()]);
        let mut seen = BTreeSet::new();
        let mut result = Vec::new();
        while let Some((project, pipeline)) = todo.pop_front() {
            if !seen.insert((project, pipeline)) {
                continue;
            }
            if seen.len() > 32 {
                warnings.push(format!(
                    "Stopped traversing child pipelines for pipeline {} after 32 pipelines",
                    root.id
                ));
                break;
            }
            let project = project.to_string();
            let pipeline = pipeline.to_string();
            let mut job_url = feedback_url(&project, &["pipelines", &pipeline, "jobs"]);
            job_url.query_pairs_mut().append_pair("scope[]", "failed");
            let (jobs, bridges) = tokio::join!(
                self.feedback_pages::<Job>(job_url),
                self.feedback_pages::<Bridge>(feedback_url(
                    &project,
                    &["pipelines", &pipeline, "bridges"]
                )),
            );
            match jobs {
                Ok(jobs) => {
                    for job in jobs.into_iter().filter(|job| job.status == "failed") {
                        let evidence = if *logs_left > 0 {
                            *logs_left -= 1;
                            match self.gitlab_job_trace(&project, job.id).await {
                                Ok(log) => Some(log),
                                Err(error) => {
                                    warnings.push(format!(
                                        "Could not fetch log for GitLab job {}: {error}",
                                        job.id
                                    ));
                                    None
                                }
                            }
                        } else {
                            None
                        };
                        result.push(job.feedback(evidence));
                    }
                }
                Err(error) => warnings.push(format!(
                    "Could not list failed jobs for GitLab pipeline {pipeline}: {error}"
                )),
            }
            match bridges {
                Ok(bridges) => {
                    for bridge in bridges
                        .into_iter()
                        .filter(|bridge| bridge.job.status == "failed")
                    {
                        match bridge.downstream_pipeline {
                            Some(child) => todo.push_back(child.key()),
                            None => result.push(bridge.job.feedback(None)),
                        }
                    }
                }
                Err(error) => warnings.push(format!(
                    "Could not list child pipelines for GitLab pipeline {pipeline}: {error}"
                )),
            }
        }
        result
    }

    async fn gitlab_job_trace(
        &self,
        project: &str,
        job: u64,
    ) -> Result<FeedbackEvidence, GitLabError> {
        let url = feedback_url(project, &["jobs", &job.to_string(), "trace"]);
        let mut response = self.send(self.request(Method::GET, url)).await?;
        let mut evidence = FeedbackEvidence::new(format!("job-{job}.log"));
        while let Some(chunk) = response.chunk().await? {
            if !evidence.append(&chunk) {
                break;
            }
        }
        Ok(evidence)
    }

    async fn feedback_pages<T: DeserializeOwned>(&self, url: Url) -> Result<Vec<T>, GitLabError> {
        let mut items = Vec::new();
        for page in 1.. {
            let mut url = url.clone();
            url.query_pairs_mut()
                .append_pair("page", &page.to_string())
                .append_pair("per_page", "100");
            let batch: Vec<T> = self.feedback_get(url).await?;
            let done = batch.len() < 100;
            items.extend(batch);
            if done {
                break;
            }
        }
        Ok(items)
    }

    async fn feedback_get<T: DeserializeOwned>(&self, url: Url) -> Result<T, GitLabError> {
        Ok(self
            .send(self.request(Method::GET, url))
            .await?
            .json()
            .await?)
    }
}

fn feedback_url(project: &str, path: &[&str]) -> Url {
    let mut url = project_api_url(project);
    url.path_segments_mut()
        .expect("GitLab API URL supports path segments")
        .extend(path.iter().copied());
    url
}

#[derive(Deserialize)]
struct MergeRequest {
    iid: u64,
    target_project_id: u64,
    sha: String,
    web_url: String,
}

impl MergeRequest {
    fn target(&self) -> FeedbackTarget {
        let slug = self
            .web_url
            .strip_prefix("https://gitlab.com/")
            .and_then(|path| path.split_once("/-/merge_requests/"))
            .map(|(slug, _)| slug)
            .unwrap_or_default();
        FeedbackTarget {
            repository: RequestRepository {
                host: API_HOST.to_owned(),
                slug: slug.to_owned(),
            },
            number: self.iid,
            head_sha: self.sha.clone(),
        }
    }
}

#[derive(Deserialize)]
struct MergeRequestDetails {
    sha: String,
    head_pipeline: Option<Pipeline>,
}

#[derive(Deserialize)]
struct Pipeline {
    id: u64,
    project_id: u64,
    sha: String,
    #[serde(rename = "ref")]
    reference: String,
    status: String,
    web_url: String,
}

impl Pipeline {
    fn key(&self) -> (u64, u64) {
        (self.project_id, self.id)
    }

    fn is_merge_ref(&self) -> bool {
        self.reference.starts_with("refs/merge-requests/")
    }

    fn kind(&self) -> FeedbackPipelineKind {
        if !self.is_merge_ref() {
            return FeedbackPipelineKind::CommitPipeline;
        }
        if self.reference.ends_with("/train") {
            FeedbackPipelineKind::MergeTrain
        } else if self.reference.ends_with("/merge") {
            FeedbackPipelineKind::MergeResult
        } else {
            FeedbackPipelineKind::MergeRequestPipeline
        }
    }
}

fn gitlab_pipeline_status(status: String) -> String {
    match status.as_str() {
        "success" => "passed".to_owned(),
        _ => status,
    }
}

#[derive(Deserialize)]
struct Job {
    id: u64,
    name: String,
    status: String,
    web_url: String,
}

impl Job {
    fn feedback(self, evidence: Option<FeedbackEvidence>) -> FeedbackJob {
        let display_name = self
            .name
            .strip_suffix(']')
            .and_then(|name| name.split_once(": ["))
            .map(|(job, values)| format!("{job} (variant: {values})"));
        FeedbackJob {
            name: self.name,
            display_name,
            url: Some(self.web_url),
            log_unavailable: evidence.is_none(),
            evidence,
        }
    }
}

#[derive(Deserialize)]
struct Bridge {
    #[serde(flatten)]
    job: Job,
    downstream_pipeline: Option<Pipeline>,
}

#[derive(Deserialize)]
struct Discussion {
    notes: Vec<Note>,
}

#[derive(Deserialize)]
struct Note {
    id: u64,
    body: String,
    system: bool,
    resolvable: bool,
    resolved: Option<bool>,
    position: Option<DiffPosition>,
}

/// Stages each unresolved discussion with its diff location and GitLab note link.
fn gitlab_review(
    discussions: Vec<Discussion>,
    request_url: &str,
    head_sha: &str,
) -> FeedbackReview {
    let mut unresolved_threads = 0;
    let mut text = String::new();
    for discussion in discussions {
        let Some(first) = discussion
            .notes
            .iter()
            .find(|note| !note.system && note.resolvable && note.resolved == Some(false))
        else {
            continue;
        };
        unresolved_threads += 1;
        let anchor = discussion
            .notes
            .iter()
            .filter(|note| !note.system)
            .find_map(|note| {
                let position = note.position.as_ref()?;
                Some((note.id, position.location()?, position.head_sha.as_deref()))
            });
        let note_id = if let Some((note_id, location, diff_head)) = anchor {
            let _ = writeln!(text, "## {location}\n");
            if let Some(diff_head) = diff_head {
                let version = if diff_head == head_sha {
                    ""
                } else {
                    " (not the current MR head; line numbers may have moved)"
                };
                let _ = writeln!(text, "Diff head: `{diff_head}`{version}\n");
            }
            note_id
        } else {
            let _ = writeln!(text, "## Merge request discussion (no file location)\n");
            first.id
        };
        let _ = writeln!(text, "{request_url}#note_{note_id}\n");
        for note in discussion.notes.iter().filter(|note| !note.system) {
            let _ = writeln!(text, "{}\n", note.body);
        }
    }
    let evidence = (!text.is_empty()).then(|| FeedbackEvidence::text("review.md".to_owned(), text));
    FeedbackReview {
        unresolved_threads,
        changes_requested: 0,
        evidence,
    }
}

#[derive(Deserialize)]
struct DiffPosition {
    head_sha: Option<String>,
    old_path: Option<String>,
    new_path: Option<String>,
    #[serde(flatten)]
    lines: DiffLines,
    line_range: Option<DiffLineRange>,
}

#[derive(Deserialize)]
struct DiffLineRange {
    start: Option<DiffLines>,
    end: Option<DiffLines>,
}

#[derive(Deserialize)]
struct DiffLines {
    old_line: Option<u64>,
    new_line: Option<u64>,
}

impl DiffPosition {
    /// Uses after-change coordinates when possible and labels before-change locations.
    fn location(&self) -> Option<String> {
        let new_path = self.new_path.as_deref();
        let old_path = self.old_path.as_deref();
        if let Some(DiffLineRange {
            start: Some(start),
            end: Some(end),
        }) = &self.line_range
        {
            for (path, start, end, before) in [
                (new_path, start.new_line, end.new_line, false),
                (old_path, start.old_line, end.old_line, true),
            ] {
                if let (Some(path), Some(start), Some(end)) = (path, start, end) {
                    return Some(diff_location(path, start, end, before));
                }
            }
            if let (Some(start), Some(end)) = (self.line_location(start), self.line_location(end)) {
                return Some(format!("{start} to {end}"));
            }
        }
        self.line_location(&self.lines)
            .or_else(|| new_path.or(old_path).map(|path| format!("`{path}`")))
    }

    fn line_location(&self, lines: &DiffLines) -> Option<String> {
        if let (Some(path), Some(line)) = (&self.new_path, lines.new_line) {
            Some(diff_location(path, line, line, false))
        } else if let (Some(path), Some(line)) = (&self.old_path, lines.old_line) {
            Some(diff_location(path, line, line, true))
        } else {
            None
        }
    }
}

fn diff_location(path: &str, start: u64, end: u64, before: bool) -> String {
    let mut location = if start == end {
        format!("`{path}:{start}`")
    } else {
        format!("`{path}:{start}-{end}`")
    };
    if before {
        location.push_str(" (before change)");
    }
    location
}

#[cfg(test)]
#[path = "tests/feedback.rs"]
mod tests;
