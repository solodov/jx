use super::*;
use crate::repository::{ForgeRepository, RemoteStatusContext};
use async_trait::async_trait;

/// Hosting operations needed for remote freshness. Provider-specific refs stay in the adapter.
#[async_trait]
pub trait RemoteStatusReader: Send + Sync {
    /// Compares two refs within one hosted repository.
    async fn compare_commits(
        &self,
        repository: &ForgeRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, WorkflowError>;

    /// Compares a fork branch with its source's default branch, if there is a source.
    async fn compare_fork(
        &self,
        fork: &ForgeRepository,
        branch: &str,
    ) -> Result<Option<ComparedFork>, WorkflowError>;
}

/// The upstream repository and comparison returned for a fork.
pub struct ComparedFork {
    pub source: ForgeRepository,
    pub source_branch: String,
    pub comparison: CommitComparison,
}

/// Relationship of a head commit to its base commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitComparison {
    pub status: ComparisonStatus,
    pub ahead_by: i64,
    pub behind_by: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonStatus {
    Ahead,
    Behind,
    Diverged,
    Identical,
    Unknown,
}

/// Compares local cached remote-trunk freshness against each supported remote.
pub async fn status_report(
    context: &RemoteStatusContext,
    workspace: StatusWorkspaceFacts,
    reader: &dyn RemoteStatusReader,
) -> Result<StatusReport, WorkflowError> {
    let mut reports = Vec::new();

    for remote in &context.remotes {
        let facts = workspace
            .remotes
            .iter()
            .find(|facts| facts.remote == remote.name)
            .ok_or_else(|| WorkflowError::MissingStatusRemote {
                remote: remote.name.to_owned(),
            })?;
        let comparison = reader
            .compare_commits(
                &remote.repository,
                &facts.trunk_git_commit_sha,
                &facts.branch,
            )
            .await?;
        let comparison = status_comparison(&facts.branch, &facts.trunk_git_commit_sha, comparison)?;

        reports.push(remote_status_report_entry(
            remote.name.clone(),
            remote.url.clone(),
            remote.repository.https_url(),
            facts,
            comparison,
        ));
    }

    Ok(StatusReport {
        remotes: reports,
        fork: None,
    })
}

/// Checks origin trunk freshness cheaply for stack status without exact GitHub commit counts.
pub async fn stack_trunk_status_report(
    context: &RepositoryContext,
    workspace: StatusWorkspaceFacts,
    github: &dyn GitHubClient,
) -> Result<RemoteStatusReport, WorkflowError> {
    let remote = &context.origin;
    let facts = workspace
        .remotes
        .iter()
        .find(|facts| facts.remote == remote.name)
        .ok_or_else(|| WorkflowError::MissingStatusRemote {
            remote: remote.name.to_owned(),
        })?;
    let branch_head_sha = github
        .branch_head_sha(&remote.github, &facts.branch)
        .await?;

    stack_trunk_status_report_from_branch_head(context, workspace, &branch_head_sha)
}

/// Builds the stack-status trunk report from a cheap live branch-head lookup.
pub fn stack_trunk_status_report_from_branch_head(
    context: &RepositoryContext,
    workspace: StatusWorkspaceFacts,
    branch_head_sha: &str,
) -> Result<RemoteStatusReport, WorkflowError> {
    let remote = &context.origin;
    let facts = workspace
        .remotes
        .iter()
        .find(|facts| facts.remote == remote.name)
        .ok_or_else(|| WorkflowError::MissingStatusRemote {
            remote: remote.name.to_owned(),
        })?;

    Ok(remote_status_report_entry(
        remote.name.to_owned(),
        remote.url.clone(),
        remote.github.https_url(),
        facts,
        stack_trunk_comparison(facts, branch_head_sha),
    ))
}

/// Returns the origin remote freshness entry from a full status report.
pub fn origin_status_report(
    context: &RepositoryContext,
    report: StatusReport,
) -> Option<RemoteStatusReport> {
    report
        .remotes
        .into_iter()
        .find(|remote| remote.name == context.origin.name)
}

/// Extends remote freshness with source/fork freshness when origin is a fork.
pub async fn remote_status_report(
    context: &RemoteStatusContext,
    workspace: StatusWorkspaceFacts,
    reader: &dyn RemoteStatusReader,
) -> Result<StatusReport, WorkflowError> {
    let mut report = status_report(context, workspace, reader).await?;
    let origin = report
        .remotes
        .iter()
        .find(|remote| remote.name == crate::repository::ORIGIN_REMOTE_NAME);
    if let Some(origin) = origin {
        if let Some(fork) = reader.compare_fork(&context.origin, &origin.branch).await? {
            let comparison = fork_status_comparison(
                &fork.source,
                &fork.source_branch,
                &context.origin,
                &origin.branch,
                fork.comparison,
            )?;
            report.fork = Some(ForkStatusReport {
                fork: context.origin.clone(),
                fork_branch: origin.branch.clone(),
                source: fork.source,
                source_branch: fork.source_branch,
                comparison,
            });
        }
    }
    Ok(report)
}

fn fork_status_comparison(
    source: &ForgeRepository,
    source_branch: &str,
    fork: &ForgeRepository,
    fork_branch: &str,
    comparison: CommitComparison,
) -> Result<ForkStatusComparison, WorkflowError> {
    let state = match comparison.status {
        ComparisonStatus::Identical => ForkStatusState::Synced,
        ComparisonStatus::Ahead => ForkStatusState::ForkAhead,
        ComparisonStatus::Behind => ForkStatusState::SourceAhead,
        ComparisonStatus::Diverged => ForkStatusState::Diverged,
        ComparisonStatus::Unknown => {
            return Err(WorkflowError::UnavailableForkComparison {
                source_repo: source.slug(),
                source_branch: source_branch.to_owned(),
                fork: fork.slug(),
                fork_branch: fork_branch.to_owned(),
            });
        }
    };

    Ok(ForkStatusComparison {
        state,
        source_ahead_by: comparison.behind_by,
        fork_ahead_by: comparison.ahead_by,
    })
}

fn status_comparison(
    branch: &str,
    local_sha: &str,
    comparison: CommitComparison,
) -> Result<StatusComparison, WorkflowError> {
    let state = match comparison.status {
        ComparisonStatus::Identical => StatusState::UpToDate,
        ComparisonStatus::Ahead => StatusState::GithubAhead,
        ComparisonStatus::Behind => StatusState::LocalAhead,
        ComparisonStatus::Diverged => StatusState::Diverged,
        ComparisonStatus::Unknown => {
            return Err(WorkflowError::UnavailableComparison {
                branch: branch.to_owned(),
                local_sha: local_sha.to_owned(),
            });
        }
    };

    Ok(StatusComparison {
        state,
        github_ahead_by: comparison.ahead_by,
        github_behind_by: comparison.behind_by,
        counts_exact: true,
    })
}

fn stack_trunk_comparison(facts: &StatusRemoteFacts, branch_head_sha: &str) -> StatusComparison {
    if branch_head_sha == facts.trunk_git_commit_sha {
        return StatusComparison {
            state: StatusState::UpToDate,
            github_ahead_by: 0,
            github_behind_by: 0,
            counts_exact: true,
        };
    }

    StatusComparison {
        state: StatusState::GithubAhead,
        github_ahead_by: 0,
        github_behind_by: 0,
        counts_exact: false,
    }
}

fn remote_status_report_entry(
    name: String,
    url: String,
    github_url: String,
    facts: &StatusRemoteFacts,
    comparison: StatusComparison,
) -> RemoteStatusReport {
    RemoteStatusReport {
        name,
        url,
        github_url,
        branch: facts.branch.clone(),
        local_trunk_sha: facts.trunk_git_commit_sha.clone(),
        local_trunk_short_sha: facts.trunk_short_commit_id.clone(),
        local_ahead_by: facts.local_ahead_by,
        comparison,
    }
}
