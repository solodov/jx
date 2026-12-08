use super::*;
use crate::gitlab::API_HOST;

/// Syncs GitLab bookmarks through jj, then reconciles existing GitLab.com merge requests.
pub(super) fn sync_gitlab_origin(
    context: &LocalRepositoryContext,
    (origin_url, identity): (&str, &RepositoryIdentity),
    rebase_strategy_override: Option<RepoSyncRebaseStrategy>,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    output: OutputMode,
) -> Result<CommandResult, CommandError> {
    let slug = format!("{}/{}", identity.owner, identity.repo);
    let rebase_strategy = rebase_strategy_override
        .unwrap_or_else(|| context.config.repo.sync_for_slug(&slug).rebase_strategy());
    if rebase_strategy == RepoSyncRebaseStrategy::StackGreenPullRequests {
        return Err(CommandError::GitLabSyncRebaseStrategy);
    }
    let target = GitSyncTarget {
        workspace_root: &context.workspace_root,
        slug,
        rebase_strategy,
    };

    let mut span = PerfLog::from_environment(environment).start(
        "sync.current_repository",
        [
            perf_attr("repo", &target.slug),
            perf_attr("provider", "gitlab"),
        ],
    );
    let result = (|| {
        run_sync_repo_checks(&target, &context.config, services, || {
            services.changed_files_for_tracked_push(target.workspace_root)
        })?;
        let git = sync_origin_git(
            &target,
            FetchOptions::default(),
            context
                .config
                .repo
                .advance_trunk_enabled_for_slug(&target.slug),
            services,
            progress,
            &mut span,
        )?;
        let bookmarks = domain::gitlab_sync_bookmarks(&git.push);
        let metadata = if identity.host == API_HOST && !bookmarks.is_empty() {
            progress.status("Syncing merge request metadata…");
            let step = span.start_step(
                "sync_merge_requests",
                [perf_attr("bookmark_count", bookmarks.len())],
            );
            let metadata = services.sync_gitlab_merge_requests(&target.slug, &bookmarks);
            span.finish_step(
                step,
                [perf_attr("updated_count", metadata.updated.len())],
                metadata.error.as_ref(),
            );
            metadata
        } else {
            GitLabSyncReport::default()
        };
        progress.finish();

        let conflicts =
            fetch_has_conflicts(&git.fetch) || !git.push.skipped_conflicted_bookmarks.is_empty();
        let project_url = format!("https://{}/{}", identity.host, target.slug);
        let stdout = render_gitlab_sync(
            &git,
            &metadata,
            origin_url,
            &project_url,
            environment.current_dir(),
            output.color,
        )?;
        Ok(CommandResult::with_exit_code(
            stdout,
            u8::from(conflicts || metadata.error.is_some()),
        ))
    })();
    record_sync_result(&mut span, &result);
    span.end();
    result
}
