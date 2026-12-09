//! Read-only GitLab.com status endpoints.

use async_trait::async_trait;
use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};

use super::client::{
    project_merge_requests_url, GitLabClient, GitLabError, GitLabMergeRequest,
    MERGE_REQUESTS_PER_PAGE,
};

/// Project-scoped facts for an MR stack, separate from mutation APIs.
#[async_trait]
pub(crate) trait GitLabStackStatusApi: Send + Sync {
    async fn authored_open_merge_requests(
        &self,
        project: &str,
    ) -> Result<Vec<GitLabMergeRequest>, GitLabError>;

    async fn merge_request_status(
        &self,
        project: &str,
        iid: u64,
    ) -> Result<Option<GitLabMergeRequestStatus>, GitLabError>;

    async fn merge_request_approvals(
        &self,
        project: &str,
        iid: u64,
    ) -> Result<Option<GitLabApprovals>, GitLabError>;
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitLabMergeRequestStatus {
    #[serde(flatten)]
    pub(crate) merge_request: GitLabMergeRequest,
    pub(crate) head_pipeline: Option<GitLabPipeline>,
    pub(crate) detailed_merge_status: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitLabPipeline {
    pub(crate) status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub(crate) struct GitLabApprovals {
    pub(crate) approved: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) approvals_required: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) approvals_left: Option<u64>,
}

impl GitLabClient {
    /// Lists all open MRs targeting this project, including forks.
    pub(crate) async fn survey_open_merge_requests(
        &self,
        project: &str,
    ) -> Result<Vec<GitLabMergeRequest>, GitLabError> {
        self.list_open_merge_requests(project, "all").await
    }

    async fn list_open_merge_requests(
        &self,
        project: &str,
        scope: &str,
    ) -> Result<Vec<GitLabMergeRequest>, GitLabError> {
        let mut requests = Vec::new();
        let mut page = 1;
        loop {
            let url = project_open_merge_requests_url(project, scope, page);
            let batch: Vec<GitLabMergeRequest> = self
                .send(self.request(Method::GET, url))
                .await?
                .json()
                .await?;
            let last_page = batch.len() < MERGE_REQUESTS_PER_PAGE;
            requests.extend(batch);
            if last_page {
                return Ok(requests);
            }
            page += 1;
        }
    }
}

#[async_trait]
impl GitLabStackStatusApi for GitLabClient {
    async fn authored_open_merge_requests(
        &self,
        project: &str,
    ) -> Result<Vec<GitLabMergeRequest>, GitLabError> {
        self.list_open_merge_requests(project, "created_by_me")
            .await
    }

    async fn merge_request_status(
        &self,
        project: &str,
        iid: u64,
    ) -> Result<Option<GitLabMergeRequestStatus>, GitLabError> {
        let url = merge_request_url(project, iid);
        match self.send(self.request(Method::GET, url)).await {
            Ok(response) => Ok(Some(response.json().await?)),
            Err(GitLabError::UnexpectedStatus(StatusCode::NOT_FOUND)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn merge_request_approvals(
        &self,
        project: &str,
        iid: u64,
    ) -> Result<Option<GitLabApprovals>, GitLabError> {
        let url = merge_request_approvals_url(project, iid);
        match self.send(self.request(Method::GET, url)).await {
            Ok(response) => Ok(Some(response.json().await?)),
            Err(
                GitLabError::UnexpectedStatus(StatusCode::NOT_FOUND)
                | GitLabError::AccessDenied(StatusCode::FORBIDDEN),
            ) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn project_open_merge_requests_url(project: &str, scope: &str, page: usize) -> Url {
    let mut url = project_merge_requests_url(project);
    url.query_pairs_mut()
        .append_pair("scope", scope)
        .append_pair("state", "opened")
        .append_pair("page", &page.to_string())
        .append_pair("per_page", &MERGE_REQUESTS_PER_PAGE.to_string());
    url
}

fn merge_request_url(project: &str, iid: u64) -> Url {
    let mut url = project_merge_requests_url(project);
    url.path_segments_mut()
        .expect("GitLab API URL has path segments")
        .push(&iid.to_string());
    url
}

fn merge_request_approvals_url(project: &str, iid: u64) -> Url {
    let mut url = merge_request_url(project, iid);
    url.path_segments_mut()
        .expect("GitLab API URL has path segments")
        .push("approvals");
    url
}

#[cfg(test)]
#[path = "tests/status.rs"]
mod tests;
