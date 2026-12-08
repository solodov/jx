use super::*;

/// Hosted remote metadata needed for read-only freshness checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRemote {
    pub name: String,
    pub url: String,
    pub repository: ForgeRepository,
}

/// Remote-status discovery is local; it does not read credentials or open an API client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteStatusContext {
    pub workspace_root: PathBuf,
    pub origin: ForgeRepository,
    pub remotes: Vec<ForgeRemote>,
    pub github_token_source: TokenSource,
}

impl RemoteStatusContext {
    /// Resolves the publishing remote and other supported API remotes from the current checkout.
    pub fn discover(environment: &RuntimeEnvironment) -> Result<Self, RepositoryError> {
        let local = LocalRepositoryContext::discover(environment)?;
        let origin = local
            .remotes
            .iter()
            .find(|remote| remote.name == ORIGIN_REMOTE_NAME)
            .ok_or(RepositoryError::MissingOrigin)?;
        if local.config.layout.is_gitlab_remote(&origin.configured_url) {
            return Err(RepositoryError::UnsupportedGitLabWorkflow);
        }
        let mut remotes = Vec::new();
        for remote in &local.remotes {
            if local.config.layout.is_gitlab_remote(&remote.configured_url) {
                continue;
            }
            if let Some(repository) = local
                .config
                .layout
                .forge_repository_for_remote(&remote.url)?
            {
                remotes.push(ForgeRemote {
                    name: remote.name.clone(),
                    url: remote.url.clone(),
                    repository,
                });
            }
        }
        let origin = remotes
            .iter()
            .find(|remote| remote.name == ORIGIN_REMOTE_NAME)
            .map(|remote| remote.repository.clone())
            .ok_or_else(|| RepositoryError::OriginNotGitHub {
                url: origin.url.clone(),
            })?;
        Ok(Self {
            workspace_root: local.workspace_root,
            origin,
            remotes,
            github_token_source: local.token_source,
        })
    }

    /// Limits the comparison to the publishing remote selected by a sync operation.
    pub(crate) fn for_sync(context: &RepositoryContext) -> Self {
        let origin = ForgeRepository::from(context.origin.github.clone());
        Self {
            workspace_root: context.workspace_root.clone(),
            origin: origin.clone(),
            remotes: vec![ForgeRemote {
                name: context.origin.name.to_owned(),
                url: context.origin.url.clone(),
                repository: origin,
            }],
            github_token_source: context.token_source.clone(),
        }
    }
}
