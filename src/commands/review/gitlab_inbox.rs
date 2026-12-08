use super::*;
use crate::gitlab::{GitLabClient, GitLabError, IncomingMergeRequest};
use crate::repository::{ForgeInstance, LayoutProvider, ORIGIN_REMOTE_NAME};

const UNSUPPORTED_SIGNALS: &[&str] = &["ci_checks", "approvals", "discussions", "merge_readiness"];

pub(super) struct GitLabInboxTarget {
    source: String,
    instance: ForgeInstance,
}

/// Selects one instance without using a token to infer the provider.
pub(super) fn select(
    request: &ReviewRequest,
    environment: &RuntimeEnvironment,
) -> Result<Option<GitLabInboxTarget>, CommandError> {
    let config = WorkflowConfig::discover_for_clone(environment)?;
    if let Some(name) = &request.source {
        let source = config.layout.sources.get(name).ok_or_else(|| {
            CommandError::Usage(clap::Error::raw(
                ErrorKind::InvalidValue,
                format!("Unknown layout source `{name}`"),
            ))
        })?;
        if source.provider == LayoutProvider::GitHub && source.host == "github.com" {
            return Ok(None);
        }
        if source.provider != LayoutProvider::GitLab {
            return Err(CommandError::Usage(clap::Error::raw(
                ErrorKind::InvalidValue,
                format!("Review is not supported for source `{name}`"),
            )));
        }
        return Ok(Some(GitLabInboxTarget {
            source: name.clone(),
            instance: ForgeInstance {
                provider: LayoutProvider::GitLab,
                host: source.host.clone(),
            },
        }));
    }
    if !config
        .layout
        .sources
        .values()
        .any(|source| source.provider == LayoutProvider::GitLab)
    {
        return Ok(None);
    }

    // The global inbox still works in directories without readable JJ metadata.
    let Ok(local) = LocalRepositoryContext::discover(environment) else {
        return Ok(None);
    };
    let origin = local.remotes.iter().find(|remote| {
        remote.name == ORIGIN_REMOTE_NAME
            && local.config.layout.is_gitlab_remote(&remote.configured_url)
    });
    let Some(origin) = origin else {
        return Ok(None);
    };
    let identity = local
        .config
        .layout
        .identity_for_remote_url(&origin.configured_url)?;
    Ok(Some(GitLabInboxTarget {
        source: identity.source,
        instance: ForgeInstance {
            provider: LayoutProvider::GitLab,
            host: identity.host,
        },
    }))
}

/// Loads a live inbox without reading or writing GitHub review state.
pub(super) fn run(
    target: &GitLabInboxTarget,
    request: &ReviewRequest,
    environment: &RuntimeEnvironment,
    progress: &dyn ProgressSink,
) -> Result<String, CommandError> {
    if request.cached || request.interactive || request.action != ReviewAction::Show {
        return Err(CommandError::Usage(clap::Error::raw(ErrorKind::ArgumentConflict,
            "GitLab review supports only the live inbox; caching, interactive mode, and review actions are not supported")));
    }
    let filters = review_filter_matchers(&request.repo_filters)?;
    let mut span = PerfLog::from_environment(environment).start(
        "review.gitlab",
        [
            perf_attr("provider", "gitlab"),
            perf_attr("host", &target.instance.host),
            perf_attr("unsupported_capabilities", UNSUPPORTED_SIGNALS.join(",")),
            perf_attr(
                "unsupported_reason",
                "not implemented for the GitLab live inbox",
            ),
        ],
    );
    progress.status("Loading GitLab merge requests…");
    let result = (|| {
        let client =
            GitLabClient::for_instance(&target.instance, environment).map_err(api_failure)?;
        load(target, request.format, &filters, &client)
    })();
    progress.finish();
    if let Err(error) = &result {
        span.record_error(error);
    }
    span.end();
    result
}

fn load(
    target: &GitLabInboxTarget,
    format: ReviewFormat,
    filters: &[ReviewFilterMatcher],
    client: &GitLabClient,
) -> Result<String, CommandError> {
    let host = &target.instance.host;
    let viewer_id = client.viewer_id().map_err(api_failure)?;
    let mut rows = client
        .incoming_reviews(host, viewer_id)
        .map_err(api_failure)?;
    if !filters.is_empty() {
        rows.retain(|row| {
            let project = &row.project;
            let name = project.rsplit('/').next().expect("nonempty project path");
            review_labels_match(
                &[
                    project.clone(),
                    name.to_owned(),
                    format!("{}:{project}", target.source),
                    format!("{host}/{project}"),
                    format!("https://{host}/{project}"),
                ],
                filters,
            )
        });
    }
    Ok(match format {
        ReviewFormat::Human => render_human(host, &rows),
        ReviewFormat::Json => format!(
            "{}\n",
            serde_json::json!({
                "provider": "gitlab", "host": host, "viewer_id": viewer_id,
                "unsupported_capabilities": UNSUPPORTED_SIGNALS,
                "merge_requests": rows,
            })
        ),
    })
}

fn render_human(host: &str, rows: &[IncomingMergeRequest]) -> String {
    let mut stdout = format!("GitLab reviews · {host}\n");
    if rows.is_empty() {
        stdout.push_str("No incoming merge requests.\n");
    }
    for row in rows {
        let draft = match row.draft {
            Some(true) => " [draft]",
            Some(false) => "",
            None => " [draft unknown]",
        };
        stdout.push_str(&format!(
            "{}!{}{draft}  {} (@{})\n  {}\n",
            row.project,
            row.iid,
            single_line(&row.title),
            single_line(&row.author),
            row.web_url
        ));
    }
    stdout.push_str("Not supported: CI checks, approvals, discussions, and merge readiness.\n");
    stdout
}

fn single_line(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

fn api_failure(error: GitLabError) -> CommandError {
    CommandError::Check {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests;
