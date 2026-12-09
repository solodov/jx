use super::*;

/// A repository identity independent of the name and destination of its layout source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostedRepository {
    pub(crate) provider: LayoutProvider,
    pub(crate) host: String,
    pub(crate) owner: String,
    pub(crate) project: String,
}

pub(crate) const GITLAB_COM: &str = "gitlab.com";

impl HostedRepository {
    /// Projects the legacy GitHub API repository into a resolved hosted identity.
    pub(crate) fn github(repository: &GitHubRepository) -> Self {
        Self {
            provider: LayoutProvider::GitHub,
            host: "github.com".to_owned(),
            owner: repository.owner.clone(),
            project: repository.name.clone(),
        }
    }

    pub(crate) fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.project)
    }

    pub(crate) fn https_url(&self) -> String {
        format!("https://{}/{}", self.host, self.slug())
    }

    pub(crate) fn branch_url(&self, branch: &str) -> String {
        let url = self.https_url();
        match self.provider {
            LayoutProvider::GitHub => format!("{url}/tree/{branch}"),
            LayoutProvider::GitLab => gitlab_branch_url(&url, branch),
        }
    }

    /// API support is narrower than Git transport for configured GitLab origins.
    pub(crate) fn supports_gitlab_api(&self) -> bool {
        self.provider == LayoutProvider::GitLab && self.host == GITLAB_COM
    }

    pub(crate) fn into_layout(self, source: String) -> RepositoryIdentity {
        RepositoryIdentity {
            source,
            host: self.host,
            owner: self.owner,
            repo: self.project,
        }
    }
}

/// Configured Git transport and parsed repository identity for the fixed origin.
#[derive(Debug)]
pub(crate) struct ResolvedOrigin<'a> {
    pub(crate) remote_url: &'a str,
    pub(crate) repository: HostedRepository,
}

/// Links to a GitLab branch without treating slashes in the ref as path separators.
pub(crate) fn gitlab_branch_url(repository_url: &str, branch: &str) -> String {
    format!(
        "{repository_url}/-/tree/{}",
        encode_url_path_segment(branch)
    )
}

pub(crate) fn gitlab_pull_request_url(repository_url: &str, iid: u64) -> String {
    format!("{repository_url}/-/merge_requests/{iid}")
}

pub(crate) fn encode_url_path_segment(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}
