use super::*;
use crate::gitlab::{GitLabError, GitLabRemoteStatusApi};

/// A configured GitLab.com remote and its resolved project, including nested groups.
pub(crate) struct GitLabStatusRemote {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) repository: RequestRepository,
}

#[derive(Debug, Error)]
pub(crate) enum GitLabRemoteStatusError {
    #[error("Local status facts did not include configured remote `{0}`")]
    MissingFacts(String),
    #[error("Could not read GitLab branch `{branch}` in `{project}`: {source}")]
    Branch {
        project: String,
        branch: String,
        source: Box<GitLabError>,
    },
    #[error("Could not compare GitLab branch `{branch}` in `{project}` with cached trunk `{cached}`: {source}")]
    Compare {
        project: String,
        branch: String,
        cached: String,
        source: Box<GitLabError>,
    },
    #[error("GitLab reported no commit difference for `{project}` branch `{branch}` even though its head differs from cached trunk `{cached}`")]
    EmptyComparison {
        project: String,
        branch: String,
        cached: String,
    },
}

/// Compares each cached trunk to its live GitLab head without fetching or changing Git refs.
pub(crate) async fn gitlab_remote_status_report(
    remotes: &[GitLabStatusRemote],
    workspace: StatusWorkspaceFacts,
    api: &dyn GitLabRemoteStatusApi,
) -> Result<StatusReport, GitLabRemoteStatusError> {
    let mut reports = Vec::with_capacity(remotes.len());
    for remote in remotes {
        let facts = workspace
            .remotes
            .iter()
            .find(|facts| facts.remote == remote.name)
            .ok_or_else(|| GitLabRemoteStatusError::MissingFacts(remote.name.clone()))?;
        let comparison = compare_trunk(&remote.repository.slug, facts, api).await?;
        reports.push(super::status::remote_status_report_entry(
            remote.name.clone(),
            remote.url.clone(),
            remote.repository.clone(),
            facts,
            comparison,
        ));
    }
    Ok(StatusReport {
        remotes: reports,
        fork: None,
    })
}

async fn compare_trunk(
    project: &str,
    facts: &StatusRemoteFacts,
    api: &dyn GitLabRemoteStatusApi,
) -> Result<StatusComparison, GitLabRemoteStatusError> {
    let cached = facts.trunk_git_commit_sha.as_str();
    let head = api
        .branch_head(project, &facts.branch)
        .await
        .map_err(|source| GitLabRemoteStatusError::Branch {
            project: project.to_owned(),
            branch: facts.branch.clone(),
            source: Box::new(source),
        })?;
    let (ahead, behind) = if head == cached {
        (0, 0)
    } else {
        // Compare pinned SHAs in both directions so a concurrent push can't skew the counts.
        futures::try_join!(
            api.count_commits(project, cached, &head),
            api.count_commits(project, &head, cached)
        )
        .map_err(|source| GitLabRemoteStatusError::Compare {
            project: project.to_owned(),
            branch: facts.branch.clone(),
            cached: cached.to_owned(),
            source: Box::new(source),
        })?
    };
    if head != cached && ahead == 0 && behind == 0 {
        return Err(GitLabRemoteStatusError::EmptyComparison {
            project: project.to_owned(),
            branch: facts.branch.clone(),
            cached: cached.to_owned(),
        });
    }

    Ok(StatusComparison {
        state: match (ahead > 0, behind > 0) {
            (false, false) => StatusState::UpToDate,
            (true, false) => StatusState::RemoteAhead,
            (false, true) => StatusState::LocalAhead,
            (true, true) => StatusState::Diverged,
        },
        remote_ahead_by: ahead,
        remote_behind_by: behind,
        counts_exact: true,
    })
}

#[cfg(test)]
#[path = "tests/gitlab_remote_status.rs"]
mod tests;
