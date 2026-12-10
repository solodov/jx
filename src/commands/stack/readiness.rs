use super::*;

/// Targets an existing request by origin and URL without entering the Git publish workflow.
pub(super) fn set_readiness(
    request: StackReadinessRequest,
    local: LocalRepositoryContext,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    perf: &PerfLog,
) -> Result<CommandResult, CommandError> {
    let origin = local
        .resolved_origin()?
        .ok_or(RepositoryError::MissingOrigin)?;
    let is_gitlab = origin.repository.provider == LayoutProvider::GitLab;
    if is_gitlab && !origin.repository.supports_gitlab_api() {
        return Err(RepositoryError::GitLabWorkflowUnsupported.into());
    }
    let repository = RequestRepository::from(&origin.repository);
    let number = request_number_for_origin(&repository, &request.url)?;
    check_interrupted()?;
    progress.status("Updating pull request readiness…");
    let mut span = perf.start(
        "stack.publish.readiness_only",
        [
            perf_attr("repo", &repository.slug),
            perf_attr("host", &repository.host),
            perf_attr("number", number),
            perf_attr("draft", request.draft),
        ],
    );
    let result = span.measure("update_request_readiness", Vec::new(), || {
        if is_gitlab {
            services
                .set_gitlab_merge_request_draft_state(&repository.slug, number, request.draft)
                .map_err(|error| CommandError::Check {
                    message: error.to_string(),
                })
        } else {
            let context = local.into_origin_context()?;
            services
                .set_github_pull_request_draft_state(&context, number, request.draft)
                .map_err(Into::into)
        }
    });
    progress.finish();
    if let Err(error) = &result {
        span.record_error(error);
    }
    span.end();
    let changed = result?;
    let link = osc8_link(&repository.request_url(number), &format!("#{number}"));
    Ok(CommandResult::success(match (changed, request.draft) {
        (true, true) => format!("Moved {link} back to draft\n"),
        (true, false) => format!("Marked {link} ready for review\n"),
        (false, true) => format!("{link} is already a draft\n"),
        (false, false) => format!("{link} is already ready for review\n"),
    }))
}

fn request_number_for_origin(
    repository: &RequestRepository,
    url: &str,
) -> Result<u64, CommandError> {
    url.rsplit('/')
        .next()
        .and_then(|number| number.parse().ok())
        .filter(|&number| number > 0 && repository.matches_request_url(number, url))
        .ok_or_else(|| {
            CommandError::Usage(clap::Error::raw(
                ErrorKind::InvalidValue,
                format!(
                    "--readiness-only needs a request URL on the current origin ({})",
                    repository.https_url()
                ),
            ))
        })
}
