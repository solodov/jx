use super::*;

/// Rebases local GitLab work, then syncs only verified published branches.
pub(super) fn sync(
    context: &LocalRepositoryContext,
    origin_url: &str,
    rebase_override: Option<RepoSyncRebaseStrategy>,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    output: OutputMode,
) -> Result<CommandResult, CommandError> {
    let gitlab = gitlab_stack::resolve_origin(context, origin_url)?;
    let slug = gitlab.repository.slug();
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
        ],
    );
    let result = (|| {
        progress.status("Snapshotting working copy…");
        services.working_copy_snapshot(target.workspace_root)?;
        progress.status("Fetching origin and rebasing local changes…");
        let outcome = fetch_origin_with_retries(&target, services)?;
        let exit_code = u8::from(fetch_has_conflicts(&outcome));
        let pushed = if exit_code == 0 {
            gitlab_stack::resync(
                context,
                &gitlab,
                origin_url,
                &outcome.branch,
                environment,
                services,
                progress,
            )?
        } else {
            0
        };
        span.set([perf_attr("pushed_branches", pushed)]);
        progress.finish();
        let stdout = render_gitlab_sync(&outcome, pushed, environment.current_dir(), output.color)?;
        Ok(CommandResult::with_exit_code(stdout, exit_code))
    })();
    record_sync_result(&mut span, &result);
    span.end();
    result
}
