//! Collect and stage feedback for a recorded revision without changing the workspace.

use std::{fs, path::Component};

use serde::Serialize;

use super::*;
use crate::domain::{FeedbackEvidence, FeedbackPipelineKind, RequestFeedback};

pub(super) struct FeedbackRequest {
    pub(super) revision: Option<String>,
    json: bool,
}

impl FeedbackRequest {
    pub(super) fn from_matches(matches: &ArgMatches) -> Self {
        Self {
            revision: matches.get_one::<String>("revision").cloned(),
            json: matches
                .get_one::<String>("format")
                .is_some_and(|value| value == "json"),
        }
    }
}

/// Defines the human and machine views of the same staged result.
pub(super) fn feedback_command() -> ClapCommand {
    ClapCommand::new("feedback")
        .about("Fetch review feedback and failed CI logs for a revision")
        .arg(Arg::new("revision").value_name("REVISION").help("One JJ revision; defaults to @ without snapshotting"))
        .arg(Arg::new("format").long("format").value_parser(["human", "json"]).default_value("human").help("Select feedback output format"))
        .after_help("Supports github.com and gitlab.com origins. CI failures are results, not command errors. Logs and review text are staged in the user cache; the output lists paths, not log contents.")
}

/// Resolves the revision, loads feedback through the configured forge, and stages its evidence.
pub(super) fn handle_feedback(
    request: FeedbackRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
) -> Result<CommandResult, CommandError> {
    let result = (|| {
        let local = LocalRepositoryContext::discover(environment)?;
        let sha = JjWorkspace::load(&local.workspace_root)?
            .resolve_commit_sha(request.revision.as_deref().unwrap_or("@"))?;
        let origin = local
            .resolved_origin()?
            .ok_or_else(|| feedback_error("Feedback requires a hosted origin"))?;
        progress.status("Fetching request feedback…");
        let feedback = services.request_feedback(&local, &origin, &sha)?;
        let report = stage_report(environment, &origin.repository, sha, feedback)?;
        Ok::<_, CommandError>(report)
    })();
    progress.finish();
    match result {
        Ok(report) => Ok(CommandResult::success(if request.json {
            format!(
                "{}\n",
                serde_json::to_string_pretty(&report).map_err(io::Error::other)?
            )
        } else {
            report.human()
        })),
        Err(error) if request.json => Ok(CommandResult::with_exit_code(
            format!("{}\n", serde_json::json!({"error": error.to_string()})),
            1,
        )),
        Err(error) => Err(error),
    }
}

pub(super) fn feedback_error(message: impl Into<String>) -> CommandError {
    CommandError::Feedback {
        message: message.into(),
    }
}

#[derive(Serialize)]
struct FeedbackReport {
    version: u8,
    repository: crate::repository::RequestRepository,
    number: u64,
    url: String,
    requested_sha: String,
    head_sha: String,
    pipelines: Vec<PipelineReport>,
    review: Option<ReviewReport>,
    warnings: Vec<String>,
}

#[derive(Serialize)]
struct PipelineReport {
    kind: FeedbackPipelineKind,
    url: String,
    sha: String,
    status: String,
    failed_jobs: Vec<JobReport>,
}

#[derive(Serialize)]
struct JobReport {
    name: String,
    display_name: Option<String>,
    url: Option<String>,
    path: Option<PathBuf>,
    truncated: bool,
    log_unavailable: bool,
}

#[derive(Serialize)]
struct ReviewReport {
    unresolved_threads: usize,
    changes_requested: usize,
    path: Option<PathBuf>,
    truncated: bool,
}

impl FeedbackReport {
    fn human(&self) -> String {
        use std::fmt::Write as _;
        let mut output = if self.repository.host == crate::repository::GITLAB_COM {
            format!("Merge request: !{}\n", self.number)
        } else {
            format!("Pull request: #{}\n", self.number)
        };
        if self.requested_sha != self.head_sha {
            let _ = writeln!(
                output,
                "Request has moved on. Showing feedback for head {}",
                self.head_sha
            );
        }
        if self.pipelines.is_empty() {
            output.push_str("No CI results available\n");
        }
        for pipeline in &self.pipelines {
            let _ = writeln!(
                output,
                "{}: {}",
                pipeline.kind.label(),
                terminal_line(&pipeline.status)
            );
            if pipeline.status == "failed" && pipeline.failed_jobs.is_empty() {
                let _ = writeln!(output, "  {}", terminal_line(&pipeline.url));
            }
            for job in &pipeline.failed_jobs {
                let _ = writeln!(
                    output,
                    "  {}",
                    terminal_line(job.display_name.as_deref().unwrap_or(&job.name))
                );
                if let Some(path) = &job.path {
                    let _ = writeln!(output, "    {}", terminal_line(&path.to_string_lossy()));
                    if job.truncated {
                        output.push_str("    Evidence truncated\n");
                    }
                }
                if job.log_unavailable {
                    output.push_str("    Log unavailable\n");
                    if let Some(url) = &job.url {
                        let _ = writeln!(output, "    {}", terminal_line(url));
                    }
                }
            }
        }
        if let Some(review) = &self.review {
            if review.unresolved_threads > 0 {
                let _ = writeln!(
                    output,
                    "Unresolved review threads: {}",
                    review.unresolved_threads
                );
            }
            if review.changes_requested > 0 {
                let _ = writeln!(output, "Changes requested: {}", review.changes_requested);
            }
            if let Some(path) = &review.path {
                let _ = writeln!(output, "  {}", terminal_line(&path.to_string_lossy()));
                if review.truncated {
                    output.push_str("  Review evidence truncated\n");
                }
            }
        }
        for warning in &self.warnings {
            let _ = writeln!(output, "Warning: {}", terminal_line(warning));
        }
        output
    }
}

/// Writes evidence to a unique private run directory and leaves only paths in the report.
fn stage_report(
    environment: &RuntimeEnvironment,
    origin: &HostedRepository,
    sha: String,
    feedback: RequestFeedback,
) -> io::Result<FeedbackReport> {
    let mut run = None;
    let mut stage = |file: Option<FeedbackEvidence>| -> io::Result<(Option<PathBuf>, bool)> {
        let Some(file) = file else {
            return Ok((None, false));
        };
        let dir = match &run {
            Some(dir) => dir,
            None => {
                let parent = cache_parent(environment, origin, &sha)?;
                fs::create_dir_all(&parent)?;
                run.insert(tempfile::Builder::new().prefix("run-").tempdir_in(parent)?)
            }
        };
        let path = dir.path().join(path_segment(&file.name)?);
        fs::write(&path, file.bytes)?;
        Ok((Some(path), file.truncated))
    };
    let pipelines = feedback
        .pipelines
        .into_iter()
        .map(|pipeline| {
            let failed_jobs = pipeline
                .jobs
                .into_iter()
                .map(|job| {
                    let (path, truncated) = stage(job.evidence)?;
                    Ok(JobReport {
                        name: job.name,
                        display_name: job.display_name,
                        url: job.url,
                        path,
                        truncated,
                        log_unavailable: job.log_unavailable,
                    })
                })
                .collect::<io::Result<_>>()?;
            Ok(PipelineReport {
                kind: pipeline.kind,
                url: pipeline.url,
                sha: pipeline.sha,
                status: pipeline.status,
                failed_jobs,
            })
        })
        .collect::<io::Result<_>>()?;
    let review = feedback
        .review
        .map(|review| -> io::Result<_> {
            let (path, truncated) = stage(review.evidence)?;
            Ok(ReviewReport {
                unresolved_threads: review.unresolved_threads,
                changes_requested: review.changes_requested,
                path,
                truncated,
            })
        })
        .transpose()?;
    if let Some(run) = run {
        let _ = run.keep();
    }
    Ok(FeedbackReport {
        version: 1,
        number: feedback.target.number,
        url: feedback.target.url(),
        repository: feedback.target.repository,
        head_sha: feedback.target.head_sha,
        requested_sha: sha,
        pipelines,
        review,
        warnings: feedback.warnings,
    })
}

fn cache_parent(
    environment: &RuntimeEnvironment,
    origin: &HostedRepository,
    sha: &str,
) -> io::Result<PathBuf> {
    let cache = environment
        .variable("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            environment
                .variable("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|path| path.join(".cache"))
        })
        .unwrap_or_else(std::env::temp_dir);
    let mut directory = cache
        .join("jx")
        .join("feedback")
        .join(path_segment(&origin.host)?);
    let slug = origin.slug();
    for part in slug.split('/').chain([sha]) {
        directory.push(path_segment(part)?);
    }
    Ok(directory)
}

fn path_segment(value: &str) -> io::Result<&str> {
    let mut components = Path::new(value).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(part)), None) if part == value => Ok(value),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid feedback path component",
        )),
    }
}

fn terminal_line(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

#[cfg(test)]
#[path = "feedback/tests.rs"]
mod tests;
