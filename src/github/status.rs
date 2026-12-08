use super::*;
use crate::{
    domain::{ComparedFork, RemoteStatusReader, WorkflowError},
    repository::{ForgeInstance, ForgeRepository, LayoutProvider, GITHUB_HOST},
};

/// Adapts GitHub comparisons to the remote-status interface.
pub(crate) struct GitHubStatusReader<G>(pub G);

#[async_trait]
impl<G: GitHubClient> RemoteStatusReader for GitHubStatusReader<G> {
    async fn compare_commits(
        &self,
        repository: &ForgeRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, WorkflowError> {
        let repository = github_repository(repository)?;
        Ok(self.0.compare_commits(&repository, base, head).await?)
    }

    async fn compare_fork(
        &self,
        fork: &ForgeRepository,
        branch: &str,
    ) -> Result<Option<ComparedFork>, WorkflowError> {
        let fork = github_repository(fork)?;
        let Some(upstream) = self.0.repository_fork(&fork).await? else {
            return Ok(None);
        };
        if upstream.source == fork {
            return Ok(None);
        }
        let source_branch = upstream
            .source_default_branch
            .unwrap_or_else(|| branch.to_owned());
        let fork_head = format!("{}:{branch}", fork.owner);
        let comparison = self
            .0
            .compare_commits(&upstream.source, &source_branch, &fork_head)
            .await?;
        Ok(Some(ComparedFork {
            source: upstream.source.into(),
            source_branch,
            comparison,
        }))
    }
}

fn github_repository(repository: &ForgeRepository) -> Result<GitHubRepository, WorkflowError> {
    if repository.instance.provider != LayoutProvider::GitHub
        || repository.instance.host != GITHUB_HOST
    {
        return Err(WorkflowError::UnsupportedForgeInstance {
            host: repository.instance.host.clone(),
        });
    }
    Ok(GitHubRepository {
        owner: repository.namespace.clone(),
        name: repository.name.clone(),
    })
}

impl From<GitHubRepository> for ForgeRepository {
    fn from(repository: GitHubRepository) -> Self {
        Self {
            instance: ForgeInstance {
                provider: LayoutProvider::GitHub,
                host: GITHUB_HOST.to_owned(),
            },
            namespace: repository.owner,
            name: repository.name,
        }
    }
}
