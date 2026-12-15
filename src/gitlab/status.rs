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

    /// Loads verified details for the selected IIDs without listing other authors.
    async fn personal_request_details(
        &self,
        _project: &str,
        _iids: &[u64],
    ) -> Result<Option<Vec<GitLabPersonalDetail>>, GitLabError> {
        Ok(None)
    }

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

/// Read-only personal status facts shared by REST and batched GraphQL.
pub(crate) struct GitLabPersonalDetail {
    pub(crate) iid: u64,
    pub(crate) state: &'static str,
    pub(crate) draft: bool,
    pub(crate) same_project: bool,
    pub(crate) title: String,
    pub(crate) branch: String,
    pub(crate) target_branch: String,
    pub(crate) pipeline_status: Option<String>,
    pub(crate) approvals: Option<GitLabApprovals>,
    pub(crate) reviewers: Vec<GitLabUser>,
    pub(crate) author: Option<GitLabUser>,
    pub(crate) sha: Option<String>,
    pub(crate) created_at: Option<String>,
    pub(crate) merge_status: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitLabMergeRequestStatus {
    #[serde(flatten)]
    pub(crate) merge_request: GitLabMergeRequest,
    pub(crate) head_pipeline: Option<GitLabPipeline>,
    pub(crate) detailed_merge_status: Option<String>,
    #[serde(default)]
    pub(crate) reviewers: Vec<GitLabUser>,
    pub(crate) author: Option<GitLabUser>,
    pub(crate) created_at: Option<String>,
    pub(crate) sha: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitLabPipeline {
    #[serde(deserialize_with = "deserialize_pipeline_status")]
    pub(crate) status: String,
}

/// Gives uppercase GraphQL and lowercase REST statuses the same spelling.
fn deserialize_pipeline_status<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let mut status = String::deserialize(deserializer)?;
    status.make_ascii_lowercase();
    Ok(status)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct GitLabUser {
    pub(crate) username: String,
    pub(crate) name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct GitLabApproval {
    pub(crate) user: GitLabUser,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub(crate) struct GitLabApprovals {
    pub(crate) approved: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) approvals_required: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) approvals_left: Option<u64>,
    #[serde(default, skip_serializing)]
    pub(crate) approved_by: Vec<GitLabApproval>,
}

#[async_trait]
impl GitLabStackStatusApi for GitLabClient {
    async fn authored_open_merge_requests(
        &self,
        project: &str,
    ) -> Result<Vec<GitLabMergeRequest>, GitLabError> {
        let mut requests = Vec::new();
        let mut page = 1;
        loop {
            let url = authored_merge_requests_url(project, page);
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

    async fn personal_request_details(
        &self,
        project: &str,
        iids: &[u64],
    ) -> Result<Option<Vec<GitLabPersonalDetail>>, GitLabError> {
        self.batched_personal_details(project, iids).await.map(Some)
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

fn authored_merge_requests_url(project: &str, page: usize) -> Url {
    let mut url = project_merge_requests_url(project);
    url.query_pairs_mut()
        .append_pair("scope", "created_by_me")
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
