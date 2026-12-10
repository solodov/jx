use super::*;

/// Syncs GitLab bookmarks through jj, then reconciles existing GitLab.com merge requests.
pub(super) fn sync_gitlab_origin(
    context: &LocalRepositoryContext,
    origin: &ResolvedOrigin<'_>,
    rebase_strategy_override: Option<RepoSyncRebaseStrategy>,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    output: OutputMode,
) -> Result<CommandResult, CommandError> {
    let target = gitlab_sync_target(context, origin, rebase_strategy_override)?;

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
        let metadata = sync_merge_requests(
            origin,
            &context.repository_root,
            &git.push,
            services,
            progress,
            &mut span,
        );
        progress.finish();

        finish_origin_sync(origin, &git, &metadata.into(), environment, output)
    })();
    record_sync_result(&mut span, &result);
    span.end();
    result
}

/// Fetches only from safe checkouts. Push is opt-in and deferred if tracked remote refs moved.
pub(super) fn sync_gitlab_global(
    context: &LocalRepositoryContext,
    origin: &ResolvedOrigin<'_>,
    rebase_strategy_override: Option<RepoSyncRebaseStrategy>,
    services: &dyn CommandServices,
) -> Result<GlobalSyncOutcome, CommandError> {
    let target = gitlab_sync_target(context, origin, rebase_strategy_override)?;
    if !services.global_fetch_ready(target.workspace_root)? {
        return Ok(GlobalSyncOutcome::Skipped(
            GlobalSyncSkipReason::UnsafeWorkingCopy,
        ));
    }

    let push_enabled = context
        .config
        .repo
        .sync_for_slug(&target.slug)
        .push_access()
        == Some(true);
    if push_enabled {
        run_sync_repo_checks(&target, &context.config, services, || {
            services.changed_files_for_tracked_push(target.workspace_root)
        })?;
    }
    let fetch = fetch_origin_with_options_and_retries(&target, services, FetchOptions::default())?;
    let mut push = empty_sync_push_outcome();
    if let Some(detail) = global_sync_conflict_detail(Some(&fetch), &push) {
        return Ok(GlobalSyncOutcome::SyncedWithConflicts { detail });
    }

    let advance = if context
        .config
        .repo
        .advance_trunk_enabled_for_slug(&target.slug)
    {
        check_interrupted()?;
        let advance = services.advance_trunk_for_sync(target.workspace_root)?;
        advance.old_short_commit_id != advance.new_short_commit_id || advance.current_updated
    } else {
        false
    };

    // Fetch refreshes all tracked origin refs. If any moved, don't treat the local push
    // plan as current in the same bulk run. Explicit current-repo sync is still available.
    if !push_enabled || fetch.changed_remote_bookmarks > 0 {
        let detail = if push_enabled {
            "tracked remote refs changed; deferred push"
        } else {
            "push access is not enabled in repo policy"
        };
        return Ok(GlobalSyncOutcome::FetchedOnly {
            detail: detail.to_owned(),
        });
    }

    check_interrupted()?;
    push = services.push_syncable_tracked(&target)?;
    let mut span = PerfLog::disabled().start("sync.gitlab_global_metadata", []);
    let metadata = sync_merge_requests(
        origin,
        &context.repository_root,
        &push,
        services,
        &SilentProgress,
        &mut span,
    );
    if let Some(error) = metadata.error {
        return Ok(GlobalSyncOutcome::Error(format!(
            "Git operations finished, but merge request metadata sync failed: {error}"
        )));
    }
    if let Some(detail) = global_sync_conflict_detail(Some(&fetch), &push) {
        return Ok(GlobalSyncOutcome::SyncedWithConflicts { detail });
    }
    let changed = advance
        || fetch.changed_remote_tags > 0
        || fetch.current_repaired
        || !fetch.rebased_commits.is_empty()
        || sync_push_changed(&push)
        || !metadata.updated.is_empty();
    Ok(if changed {
        GlobalSyncOutcome::Synced
    } else {
        GlobalSyncOutcome::Skipped(GlobalSyncSkipReason::UpToDate)
    })
}

fn gitlab_sync_target<'a>(
    context: &'a LocalRepositoryContext,
    origin: &ResolvedOrigin<'_>,
    override_strategy: Option<RepoSyncRebaseStrategy>,
) -> Result<GitSyncTarget<'a>, CommandError> {
    let mut target = GitSyncTarget::for_local(context, origin.repository.slug());
    if let Some(strategy) = override_strategy {
        target.rebase_strategy = strategy;
    }
    if target.rebase_strategy == RepoSyncRebaseStrategy::StackGreenPullRequests {
        return Err(CommandError::GitLabSyncRebaseStrategy);
    }
    Ok(target)
}

fn sync_merge_requests(
    origin: &ResolvedOrigin<'_>,
    repository_root: &Path,
    push: &SyncPushOutcome,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    span: &mut PerfSpan,
) -> GitLabSyncReport {
    let bookmarks = domain::gitlab_sync_bookmarks(push);
    if !origin.repository.supports_gitlab_api() || bookmarks.is_empty() {
        return GitLabSyncReport::default();
    }
    progress.status("Syncing merge request metadata…");
    let step = span.start_step(
        "sync_merge_requests",
        [perf_attr("bookmark_count", bookmarks.len())],
    );
    let repository = RequestRepository::from(&origin.repository);
    let metadata = match read_origin_stack_metadata(
        repository_root,
        &repository,
        StackMetadataTrust::Verified,
    ) {
        Ok(metadata) => services.sync_gitlab_merge_requests(&repository, &bookmarks, &metadata),
        Err(error) => GitLabSyncReport {
            error: Some(error.to_string()),
            ..Default::default()
        },
    };
    span.finish_step(
        step,
        [perf_attr("updated_count", metadata.updated.len())],
        metadata.error.as_ref(),
    );
    metadata
}
