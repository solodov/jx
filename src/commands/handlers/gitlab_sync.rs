use super::*;

/// Updates a GitLab checkout through Git and Jujutsu; it never pushes or queries MRs.
pub(super) fn sync_local(
    context: &LocalRepositoryContext,
    origin_url: &str,
    rebase_override: Option<RepoSyncRebaseStrategy>,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    output: OutputMode,
) -> Result<CommandResult, CommandError> {
    let repository = context.config.layout.identity_for_remote_url(origin_url)?;
    let slug = repository.slug();
    let strategy = rebase_override
        .unwrap_or_else(|| context.config.repo.sync_for_slug(&slug).rebase_strategy());
    if strategy != RepoSyncRebaseStrategy::Always {
        return Err(CommandError::Check {
            message: "GitLab sync cannot check merge-request CI to protect stacks. Use `jx sync --rebase` to rebase without that check.".to_owned(),
        });
    }

    let target = OriginFetchTarget {
        workspace_root: &context.workspace_root,
        repository_slug: slug,
        rebase_strategy: strategy,
    };
    let mut span = PerfLog::from_environment(environment).start(
        "sync.current_repository",
        [
            perf_attr("repo", &target.repository_slug),
            perf_attr("provider", "gitlab"),
            perf_attr("local_only", true),
        ],
    );
    let result = (|| {
        progress.status("Snapshotting working copy…");
        services.working_copy_snapshot(target.workspace_root)?;
        progress.status("Fetching origin and rebasing local changes…");
        let outcome = fetch_origin_with_retries(&target, services)?;
        progress.finish();
        let exit_code = u8::from(fetch_has_conflicts(&outcome));
        let stdout = render_local_sync(&outcome, environment.current_dir(), output.color)?;
        Ok(CommandResult::with_exit_code(stdout, exit_code))
    })();
    record_sync_result(&mut span, &result);
    span.end();
    result
}
