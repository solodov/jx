use super::*;

/// Moves a stack and repairs its saved ancestry without contacting the hosting service.
pub(super) fn run(
    local: &LocalRepositoryContext,
    request: &StackMoveRequest,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
) -> Result<CommandResult, CommandError> {
    let remote = local
        .origin_remote()
        .ok_or(RepositoryError::MissingOrigin)?;
    let origin = local
        .resolved_origin()?
        .ok_or_else(|| RepositoryError::OriginNotGitHub {
            url: remote.url.clone(),
        })?;
    let repository = RequestRepository::from(&origin.repository);
    let trust = match origin.repository.provider {
        LayoutProvider::GitHub => StackMetadataTrust::Legacy,
        LayoutProvider::GitLab => StackMetadataTrust::ExtendVerified,
    };
    let result = (|| {
        let metadata = read_origin_stack_metadata(&local.repository_root, &repository, trust)?;
        let target = GitSyncTarget::for_local(local, repository.slug.clone());
        progress.status(stack_move_status(&request.revisions));
        let outcome =
            services.move_stack(target.workspace_root, &request.revisions, &request.target)?;

        progress.status("Refreshing local stack metadata…");
        let branches = services.local_stack_branches(&target)?;
        let metadata = apply_local_stack_branches(&branches, &metadata);
        write_origin_stack_metadata(&local.repository_root, &repository, &metadata)?;
        Ok(CommandResult::success(render_stack_move(
            &outcome,
            &request.target,
            &request.revisions,
        )))
    })();
    progress.finish();
    result
}
