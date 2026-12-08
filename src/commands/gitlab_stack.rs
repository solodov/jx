use super::*;
use crate::gitlab::{GitLabClient, GitLabError, MergeRequest};
use crate::jj::StackBranchPush;
use crate::repository::{
    GitLabStackFile, GitLabStackState, LayoutSourceConfig, PublishedGitLabBranch,
};

mod publish;
pub(super) use publish::publish;

pub(super) struct GitLabOrigin<'a> {
    pub(super) repository: ForgeRepository,
    source: &'a LayoutSourceConfig,
}

/// Verifies the saved requests and pushes only their rebased source branches.
pub(super) fn resync(
    context: &LocalRepositoryContext,
    gitlab: &GitLabOrigin<'_>,
    origin: &str,
    target_trunk: &str,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
) -> Result<usize, CommandError> {
    resync_with(
        context,
        &gitlab.repository,
        origin,
        target_trunk,
        services,
        progress,
        || GitLabClient::for_source(gitlab.source, environment).map_err(api_failure),
    )
}

fn resync_with(
    context: &LocalRepositoryContext,
    repository: &ForgeRepository,
    origin: &str,
    target_trunk: &str,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    client: impl FnOnce() -> Result<GitLabClient, CommandError>,
) -> Result<usize, CommandError> {
    let Some(file) = GitLabStackFile::open(&context.repository_root, false)? else {
        return Ok(0);
    };
    let Some(mut state) = file.read()? else {
        return Ok(0);
    };
    check_repository(&state, repository)?;
    let slug = repository.slug();
    if context.config.repo.sync_for_slug(&slug).push_access() == Some(false) {
        return Ok(0);
    }

    let mut jj = JjWorkspace::load(&context.workspace_root)?;
    let mut changes = Vec::new();
    for (branch, saved) in &state.branches {
        let local = jj.local_bookmark_commit_id(branch)?;
        let remote = jj.origin_bookmark_commit_id(branch)?;
        if local == saved.pushed_commit && remote.as_deref() == Some(&local) {
            continue;
        }
        let base = if saved.target_branch == target_trunk {
            origin_commit(&jj, target_trunk)?
        } else if state.branches.contains_key(&saved.target_branch) {
            jj.local_bookmark_commit_id(&saved.target_branch)?
        } else {
            return Err(failed(format!(
                "Cannot verify target `{}` of published branch `{branch}`; republish the stack",
                saved.target_branch
            )));
        };
        changes.push(StackBranchPush {
            branch: branch.clone(),
            commit: local,
            change: saved.change_id.clone(),
            previous: Some(saved.pushed_commit.clone()),
            base_branch: saved.target_branch.clone(),
            base_commit: base,
        });
    }
    if changes.is_empty() {
        return Ok(0);
    }
    jj.check_stack_origin(origin)?;
    progress.status("Verifying published GitLab merge requests…");
    let api = client()?;
    verify_for_resync(&api, repository, &state)?;
    let names = changes
        .iter()
        .map(|branch| branch.branch.clone())
        .collect::<Vec<_>>();
    let changed_files = jj.changed_files_for_bookmarks(&names)?;
    run_selected_repo_checks(
        &context.workspace_root,
        services,
        RepoCheckTrigger::Sync,
        context
            .config
            .repo
            .checks_for_slug(&slug, RepoCheckTrigger::Sync, &changed_files),
    )?;
    progress.status("Pushing rebased GitLab branches…");
    let pushes = jj.push_checked_stack(origin, &changes)?;
    for branch in changes {
        state
            .branches
            .get_mut(&branch.branch)
            .expect("saved branch")
            .pushed_commit = branch.commit;
    }
    file.write(&state)?;
    Ok(pushes.iter().map(|push| push.pushed_refs).sum())
}

fn verify_for_resync(
    api: &GitLabClient,
    repository: &ForgeRepository,
    state: &GitLabStackState,
) -> Result<(), CommandError> {
    let project = api.project_id(repository).map_err(api_failure)?;
    if project != state.project_id {
        return Err(failed(
            "GitLab project ID changed; refusing to push the saved stack",
        ));
    }
    for (branch, saved) in &state.branches {
        let request = api.get(project, saved.iid).map_err(api_failure)?;
        validate_request(&request, project, branch, Some(saved.iid))?;
        require_target(&request, &saved.target_branch)?;
    }
    Ok(())
}

/// Resolves the configured origin, not an `insteadOf` transport URL.
pub(super) fn resolve_origin<'a>(
    context: &'a LocalRepositoryContext,
    origin: &str,
) -> Result<GitLabOrigin<'a>, CommandError> {
    let (source, identity) = context
        .config
        .layout
        .gitlab_source_for_remote(origin)?
        .ok_or_else(|| failed("Origin is not a configured GitLab source"))?;
    let repository = ForgeRepository {
        instance: crate::repository::ForgeInstance {
            provider: source.provider,
            host: source.host.clone(),
        },
        namespace: identity.owner,
        name: identity.repo,
    };
    Ok(GitLabOrigin { repository, source })
}

fn check_repository(
    state: &GitLabStackState,
    repository: &ForgeRepository,
) -> Result<(), CommandError> {
    if state.host != repository.instance.host || state.project != repository.slug() {
        return Err(failed("Saved GitLab stack belongs to a different origin; refusing to reuse its merge requests"));
    }
    Ok(())
}

fn validate_request(
    request: &MergeRequest,
    project: u64,
    branch: &str,
    iid: Option<u64>,
) -> Result<(), CommandError> {
    if request.iid == 0
        || iid.is_some_and(|iid| request.iid != iid)
        || request.source_project_id != Some(project)
        || request.target_project_id != project
        || request.source_branch != branch
        || request.state != "opened"
    {
        return Err(failed(format!(
            "Cannot verify an open same-project GitLab merge request for `{branch}`"
        )));
    }
    Ok(())
}

fn require_target(request: &MergeRequest, expected: &str) -> Result<(), CommandError> {
    if request.target_branch != expected {
        return Err(failed(format!(
            "GitLab MR !{} does not target `{expected}`; refusing to guess its base",
            request.iid
        )));
    }
    Ok(())
}

fn origin_commit(jj: &JjWorkspace, branch: &str) -> Result<String, CommandError> {
    jj.origin_bookmark_commit_id(branch)?.ok_or_else(|| {
        failed(format!(
            "Missing `{branch}@origin`; fetch origin before publishing"
        ))
    })
}

fn api_failure(error: GitLabError) -> CommandError {
    failed(error.to_string())
}

fn failed(message: impl Into<String>) -> CommandError {
    CommandError::Check {
        message: message.into(),
    }
}

#[cfg(test)]
mod tests;
