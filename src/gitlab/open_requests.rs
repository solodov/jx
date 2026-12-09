//! Batched, read-only GitLab.com open merge request listing.

use std::collections::BTreeSet;

use reqwest::{Method, RequestBuilder, Url};
use serde::{Deserialize, Serialize};

use super::client::{GitLabClient, GitLabError, API_HOST};

impl GitLabClient {
    /// Loads open merge requests and their statuses together in one GraphQL page.
    pub(crate) async fn open_request_page(
        &self,
        project: &str,
        cursor: Option<&str>,
    ) -> Result<GitLabOpenRequestPage, GitLabError> {
        let response: OpenRequestResponse = self
            .send(self.open_request_query(project, cursor))
            .await?
            .json()
            .await?;
        response.into_page()
    }

    fn open_request_query(&self, project: &str, cursor: Option<&str>) -> RequestBuilder {
        let url = Url::parse(&format!("https://{API_HOST}/api/graphql")).expect("valid GitLab URL");
        self.request(Method::POST, url).json(&OpenRequestQuery {
            query: OPEN_REQUEST_QUERY,
            variables: OpenRequestVariables { project, cursor },
        })
    }
}

/// Collects validated pages without retrying duplicate cursors or returning incomplete results.
pub(crate) async fn collect_open_request_pages(
    mut fetch_page: impl AsyncFnMut(usize, Option<&str>) -> Result<GitLabOpenRequestPage, GitLabError>,
) -> Result<Vec<GitLabOpenRequest>, GitLabError> {
    let mut requests = Vec::new();
    let mut seen_requests = BTreeSet::new();
    let mut seen_cursors = BTreeSet::new();
    let mut cursor = None;
    let mut page_number = 1;
    loop {
        let page = fetch_page(page_number, cursor.as_deref()).await?;
        requests.extend(
            page.nodes
                .into_iter()
                .flatten()
                .filter(|request| seen_requests.insert(request.iid)),
        );
        if !page.page_info.has_next_page {
            return Ok(requests);
        }
        let next = page
            .page_info
            .end_cursor
            .filter(|cursor| !cursor.is_empty());
        let Some(next) = next else {
            return Err(GitLabError::OpenRequestPagination(
                "missing next page cursor",
            ));
        };
        if !seen_cursors.insert(next.clone()) {
            return Err(GitLabError::OpenRequestPagination(
                "repeated next page cursor",
            ));
        }
        cursor = Some(next);
        page_number += 1;
    }
}

#[derive(Serialize)]
struct OpenRequestQuery<'a> {
    query: &'static str,
    variables: OpenRequestVariables<'a>,
}

#[derive(Serialize)]
struct OpenRequestVariables<'a> {
    project: &'a str,
    cursor: Option<&'a str>,
}

const OPEN_REQUEST_QUERY: &str = r#"
query($project: ID!, $cursor: String) {
  project(fullPath: $project) {
    mergeRequests(state: opened, draft: false, first: 100, after: $cursor) {
      pageInfo { hasNextPage endCursor }
      nodes {
        iid title sourceBranch targetBranch draft createdAt
        sourceProject { fullPath }
        author { username name }
        headPipeline { status }
        approved approvalsRequired detailedMergeStatus
        reviewers(first: 20) { nodes { username name } }
        approvedBy(first: 20) { nodes { username name } }
      }
    }
  }
}
"#;

#[derive(Deserialize)]
struct OpenRequestResponse {
    data: Option<OpenRequestData>,
    #[serde(default)]
    errors: Vec<OpenRequestError>,
}

impl OpenRequestResponse {
    fn into_page(self) -> Result<GitLabOpenRequestPage, GitLabError> {
        if !self.errors.is_empty() {
            let message = self
                .errors
                .into_iter()
                .map(|error| error.message)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(GitLabError::OpenRequestGraphQl { message });
        }
        self.data
            .and_then(|data| data.project)
            .and_then(|project| project.merge_requests)
            .ok_or_else(|| GitLabError::OpenRequestGraphQl {
                message: "project or merge requests are not visible to this token".to_owned(),
            })
    }
}

#[derive(Deserialize)]
struct OpenRequestError {
    message: String,
}

#[derive(Deserialize)]
struct OpenRequestData {
    project: Option<OpenRequestProject>,
}

#[derive(Deserialize)]
struct OpenRequestProject {
    #[serde(rename = "mergeRequests")]
    merge_requests: Option<GitLabOpenRequestPage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitLabOpenRequestPage {
    nodes: Vec<Option<GitLabOpenRequest>>,
    page_info: PageInfo,
}

impl GitLabOpenRequestPage {
    /// Counts requests returned on this page before cross-page de-duplication.
    pub(crate) fn request_count(&self) -> usize {
        self.nodes.iter().flatten().count()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitLabOpenRequest {
    #[serde(deserialize_with = "deserialize_iid")]
    pub(crate) iid: u64,
    pub(crate) title: String,
    pub(crate) source_branch: String,
    pub(crate) target_branch: String,
    pub(crate) draft: bool,
    pub(crate) created_at: Option<String>,
    pub(crate) source_project: Option<OpenRequestSourceProject>,
    pub(crate) author: Option<super::status::GitLabUser>,
    pub(crate) head_pipeline: Option<super::status::GitLabPipeline>,
    pub(crate) approved: Option<bool>,
    pub(crate) approvals_required: Option<u64>,
    pub(crate) detailed_merge_status: Option<String>,
    pub(crate) reviewers: Option<OpenRequestUsers>,
    pub(crate) approved_by: Option<OpenRequestUsers>,
}

#[derive(Deserialize)]
pub(crate) struct OpenRequestUsers {
    pub(crate) nodes: Vec<super::status::GitLabUser>,
}

#[derive(Deserialize)]
pub(crate) struct OpenRequestSourceProject {
    #[serde(rename = "fullPath")]
    pub(crate) full_path: String,
}

fn deserialize_iid<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    String::deserialize(deserializer)?
        .parse()
        .map_err(serde::de::Error::custom)
}

#[cfg(test)]
#[path = "tests/open_requests.rs"]
mod tests;
