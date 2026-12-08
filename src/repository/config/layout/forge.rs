use super::*;

/// The hosting service serving a repository, independent of its Git transport URL.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ForgeInstance {
    pub provider: LayoutProvider,
    pub host: String,
}

/// A repository on a specific hosting instance, with its full namespace path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForgeRepository {
    pub instance: ForgeInstance,
    pub namespace: String,
    pub name: String,
}

impl ForgeRepository {
    /// Returns the repository path within its instance.
    pub fn slug(&self) -> String {
        format!("{}/{}", self.namespace, self.name)
    }

    /// Returns the repository's browser URL, not its clone address.
    pub fn https_url(&self) -> String {
        format!("https://{}/{}", self.instance.host, self.slug())
    }
}

pub(crate) const GITHUB_HOST: &str = "github.com";

impl LayoutConfig {
    /// Resolves a Git remote to an instance supported by the API integration.
    /// Unknown Git hosts remain usable for Git transport but do not get an API client.
    pub(in crate::repository) fn forge_repository_for_remote(
        &self,
        remote_url: &str,
    ) -> Result<Option<ForgeRepository>, RepositoryError> {
        let Some((host, path)) = explicit_url_host_and_path(remote_url.trim()) else {
            return Ok(None);
        };
        let Ok(host) = normalize_host(host) else {
            return Ok(None);
        };
        let sources = self.sources_for_host(&host).collect::<Vec<_>>();
        let provider = match sources.as_slice() {
            [source, rest @ ..] if rest.iter().all(|other| other.provider == source.provider) => {
                source.provider
            }
            [] if host == GITHUB_HOST => LayoutProvider::GitHub,
            [] => return Ok(None),
            _ => {
                return Err(RepositoryError::AmbiguousLayoutHost {
                    host: host.clone(),
                    sources: sources.iter().map(|source| source.name.clone()).collect(),
                })
            }
        };
        let (namespace, name) = match provider {
            LayoutProvider::GitHub if host == GITHUB_HOST => {
                let Ok(path) = parse_repository_path(remote_url, path, Some(provider)) else {
                    return Ok(None);
                };
                path
            }
            // GitLab and GitHub mirrors are clone-only until they have API adapters.
            LayoutProvider::GitHub | LayoutProvider::GitLab => return Ok(None),
        };
        Ok(Some(ForgeRepository {
            instance: ForgeInstance { provider, host },
            namespace,
            name,
        }))
    }
}
