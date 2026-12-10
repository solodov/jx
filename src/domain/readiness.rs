use super::*;

/// Validates local and GitHub assumptions before a publishing command mutates state.
pub async fn check_readiness(
    context: &RepositoryContext,
    workspace: WorkspaceFacts,
    github: &dyn GitHubClient,
) -> Result<CheckReport, WorkflowError> {
    let user = github.authenticated_user().await?;
    let access = github.repository_access(&context.origin.github).await?;
    ensure_repository_access(&context.origin.github, &access)?;
    let bookmark = plan_bookmark(BookmarkPlanRequest {
        github_login: &user.login,
        task_id: None,
        workspace: &workspace,
    })?;

    Ok(CheckReport {
        repository: repository_summary(context),
        workspace: CheckWorkspaceSummary {
            trunk_branch: workspace.origin_branch,
            trunk_short_commit_id: workspace.trunk.short_commit_id,
            current_short_commit_id: workspace.target_change.short_commit_id,
            current_is_empty: workspace.target_change.is_empty,
            stack_index: workspace.stack_index,
        },
        github: GitHubReadiness {
            login: user.login,
            default_branch: access.default_branch,
            can_push: access.can_push,
        },
        bookmark,
    })
}

/// Plans the PR bookmark intent without jj mutation.
pub async fn bookmark_report(
    context: &RepositoryContext,
    workspace: WorkspaceFacts,
    github: &dyn GitHubClient,
    task_id: Option<String>,
) -> Result<BookmarkReport, WorkflowError> {
    let user = github.authenticated_user().await?;
    let access = github.repository_access(&context.origin.github).await?;
    ensure_repository_access(&context.origin.github, &access)?;
    let bookmark = plan_bookmark(BookmarkPlanRequest {
        github_login: &user.login,
        task_id: task_id.as_deref(),
        workspace: &workspace,
    })?;

    Ok(BookmarkReport {
        repository: repository_summary(context),
        task_id,
        bookmark,
    })
}

/// Why an exact existing request cannot be transitioned by the dashboard action.
#[derive(Debug, PartialEq, Eq, Error)]
pub enum RequestReadinessError {
    #[error("The request is not open or was not found. Refresh stack status and try again.")]
    NotOpen,
    #[error(
        "Readiness-only updates are limited to requests authored by the authenticated account."
    )]
    NotAuthor,
    #[error("The host did not confirm the requested readiness.")]
    Unconfirmed,
    #[error("Removing the draft marker would leave an empty request title.")]
    EmptyTitle,
}

/// Checks live ownership and lifecycle before deciding whether a readiness write is needed.
pub(crate) fn should_change_request_readiness(
    open: bool,
    author: Option<&str>,
    viewer: &str,
    draft: bool,
    desired_draft: bool,
) -> Result<bool, RequestReadinessError> {
    if !open {
        return Err(RequestReadinessError::NotOpen);
    }
    if viewer.is_empty() || !author.is_some_and(|author| author.eq_ignore_ascii_case(viewer)) {
        return Err(RequestReadinessError::NotAuthor);
    }
    Ok(draft != desired_draft)
}

#[cfg(test)]
#[path = "tests/request_readiness.rs"]
mod request_readiness_tests;

fn ensure_repository_access(
    repository: &GitHubRepository,
    access: &RepositoryAccess,
) -> Result<(), WorkflowError> {
    let slug = repository.slug();

    if !access.can_read {
        return Err(WorkflowError::MissingReadAccess { repository: slug });
    }

    if !access.can_push {
        return Err(WorkflowError::MissingPushAccess { repository: slug });
    }

    Ok(())
}
