//! Authenticated GitLab.com reads for remote trunk freshness.

use super::{client::project_api_url, GitLabClient, GitLabError};
use async_trait::async_trait;
use reqwest::{Method, Url};
use serde::Deserialize;

/// Reads a live branch and counts commits unique to one side of a pinned comparison.
#[async_trait]
pub(crate) trait GitLabRemoteStatusApi: Sync {
    async fn branch_head(&self, project: &str, branch: &str) -> Result<String, GitLabError>;
    async fn count_commits(&self, project: &str, from: &str, to: &str) -> Result<i64, GitLabError>;
}

#[async_trait]
impl GitLabRemoteStatusApi for GitLabClient {
    async fn branch_head(&self, project: &str, branch: &str) -> Result<String, GitLabError> {
        let result: BranchHead = self
            .send(self.request(Method::GET, repository_url(project, &["branches", branch])))
            .await?
            .json()
            .await?;
        Ok(result.commit.id)
    }

    async fn count_commits(&self, project: &str, from: &str, to: &str) -> Result<i64, GitLabError> {
        let result: CommitRange = self
            .send(self.request(Method::GET, comparison_url(project, from, to)))
            .await?
            .json()
            .await?;
        // Authenticated comparisons return all commits even if the file diff timed out.
        Ok(result.commits.len() as i64)
    }
}

fn comparison_url(project: &str, from: &str, to: &str) -> Url {
    let mut url = repository_url(project, &["compare"]);
    url.query_pairs_mut()
        .append_pair("from", from)
        .append_pair("to", to)
        .append_pair("straight", "true");
    url
}

fn repository_url(project: &str, path: &[&str]) -> Url {
    let mut url = project_api_url(project);
    url.path_segments_mut()
        .expect("GitLab API URL supports path segments")
        .push("repository")
        .extend(path);
    url
}

#[derive(Deserialize)]
struct BranchHead {
    commit: CommitHead,
}

#[derive(Deserialize)]
struct CommitHead {
    id: String,
}

#[derive(Deserialize)]
struct CommitRange {
    commits: Vec<serde::de::IgnoredAny>,
}

#[cfg(test)]
#[path = "tests/remote_status.rs"]
mod tests;
