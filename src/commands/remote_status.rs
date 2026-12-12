use super::*;

/// Resolves the same checkout identity for individual and global remote-status runs.
pub(super) enum RemoteStatusTarget {
    GitHub(Box<RepositoryContext>),
    GitLab {
        workspace_root: PathBuf,
        repository: RequestRepository,
        remotes: Vec<domain::GitLabStatusRemote>,
    },
}

impl RemoteStatusTarget {
    /// Uses actual remote URLs, not layout guesses, to decide which API is safe to call.
    pub(super) fn discover(environment: &RuntimeEnvironment) -> Result<Self, CommandError> {
        let local = LocalRepositoryContext::discover(environment)?;
        let origin = local.resolved_origin()?;
        let Some(origin) =
            origin.filter(|origin| origin.repository.provider == LayoutProvider::GitLab)
        else {
            return Ok(Self::GitHub(Box::new(local.into_origin_context()?)));
        };
        if !origin.repository.supports_gitlab_api() {
            return Err(CommandError::Check {
                message: "Remote status supports GitLab.com, not self-managed GitLab hosts."
                    .to_owned(),
            });
        }
        let remotes = local
            .remotes
            .iter()
            .filter_map(|remote| {
                let hosted = local
                    .config
                    .layout
                    .hosted_repository_for_remote(&remote.url)
                    .ok()
                    .flatten()?;
                hosted
                    .supports_gitlab_api()
                    .then(|| domain::GitLabStatusRemote {
                        name: remote.name.clone(),
                        url: remote.url.clone(),
                        repository: (&hosted).into(),
                    })
            })
            .collect();
        Ok(Self::GitLab {
            repository: (&origin.repository).into(),
            workspace_root: local.workspace_root,
            remotes,
        })
    }

    pub(super) fn repository(&self) -> RequestRepository {
        match self {
            Self::GitHub(context) => context.origin.github.clone().into(),
            Self::GitLab { repository, .. } => repository.clone(),
        }
    }

    pub(super) fn workspace_root(&self) -> &Path {
        match self {
            Self::GitHub(context) => &context.workspace_root,
            Self::GitLab { workspace_root, .. } => workspace_root,
        }
    }
}
