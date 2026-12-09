//! Batched, read-only GitLab.com stack survey.

use std::collections::BTreeSet;

use reqwest::{Method, RequestBuilder, Url};
use serde::{Deserialize, Serialize};

use super::client::{GitLabClient, GitLabError, API_HOST};

impl GitLabClient {
    /// Loads open merge requests and their statuses together in one GraphQL page.
    pub(crate) async fn survey_page(
        &self,
        project: &str,
        cursor: Option<&str>,
    ) -> Result<GitLabSurveyPage, GitLabError> {
        let response: SurveyResponse = self
            .send(self.survey_request(project, cursor))
            .await?
            .json()
            .await?;
        response.into_page()
    }

    fn survey_request(&self, project: &str, cursor: Option<&str>) -> RequestBuilder {
        let url = Url::parse(&format!("https://{API_HOST}/api/graphql")).expect("valid GitLab URL");
        self.request(Method::POST, url).json(&SurveyQuery {
            query: SURVEY_QUERY,
            variables: SurveyVariables { project, cursor },
        })
    }
}

/// Collects validated pages without retrying duplicate cursors or returning incomplete results.
pub(crate) async fn collect_survey_pages(
    mut fetch_page: impl AsyncFnMut(usize, Option<&str>) -> Result<GitLabSurveyPage, GitLabError>,
) -> Result<Vec<GitLabSurveyRequest>, GitLabError> {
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
            return Err(GitLabError::SurveyPagination("missing next page cursor"));
        };
        if !seen_cursors.insert(next.clone()) {
            return Err(GitLabError::SurveyPagination("repeated next page cursor"));
        }
        cursor = Some(next);
        page_number += 1;
    }
}

#[derive(Serialize)]
struct SurveyQuery<'a> {
    query: &'static str,
    variables: SurveyVariables<'a>,
}

#[derive(Serialize)]
struct SurveyVariables<'a> {
    project: &'a str,
    cursor: Option<&'a str>,
}

const SURVEY_QUERY: &str = r#"
query($project: ID!, $cursor: String) {
  project(fullPath: $project) {
    mergeRequests(state: opened, first: 100, after: $cursor) {
      pageInfo { hasNextPage endCursor }
      nodes {
        iid title sourceBranch targetBranch draft
        sourceProject { fullPath }
        author { username }
        headPipeline { status }
        approved approvalsRequired detailedMergeStatus
      }
    }
  }
}
"#;

#[derive(Deserialize)]
struct SurveyResponse {
    data: Option<SurveyData>,
    #[serde(default)]
    errors: Vec<SurveyError>,
}

impl SurveyResponse {
    fn into_page(self) -> Result<GitLabSurveyPage, GitLabError> {
        if !self.errors.is_empty() {
            let message = self
                .errors
                .into_iter()
                .map(|error| error.message)
                .collect::<Vec<_>>()
                .join("; ");
            return Err(GitLabError::SurveyGraphQl { message });
        }
        self.data
            .and_then(|data| data.project)
            .and_then(|project| project.merge_requests)
            .ok_or_else(|| GitLabError::SurveyGraphQl {
                message: "project or merge requests are not visible to this token".to_owned(),
            })
    }
}

#[derive(Deserialize)]
struct SurveyError {
    message: String,
}

#[derive(Deserialize)]
struct SurveyData {
    project: Option<SurveyProject>,
}

#[derive(Deserialize)]
struct SurveyProject {
    #[serde(rename = "mergeRequests")]
    merge_requests: Option<GitLabSurveyPage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitLabSurveyPage {
    nodes: Vec<Option<GitLabSurveyRequest>>,
    page_info: PageInfo,
}

impl GitLabSurveyPage {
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
pub(crate) struct GitLabSurveyRequest {
    #[serde(deserialize_with = "deserialize_iid")]
    pub(crate) iid: u64,
    pub(crate) title: String,
    pub(crate) source_branch: String,
    pub(crate) target_branch: String,
    pub(crate) draft: bool,
    pub(crate) source_project: Option<SurveySourceProject>,
    pub(crate) author: Option<SurveyAuthor>,
    pub(crate) head_pipeline: Option<super::status::GitLabPipeline>,
    pub(crate) approved: Option<bool>,
    pub(crate) approvals_required: Option<u64>,
    pub(crate) detailed_merge_status: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct SurveySourceProject {
    #[serde(rename = "fullPath")]
    pub(crate) full_path: String,
}

#[derive(Deserialize)]
pub(crate) struct SurveyAuthor {
    pub(crate) username: String,
}

fn deserialize_iid<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    String::deserialize(deserializer)?
        .parse()
        .map_err(serde::de::Error::custom)
}

#[cfg(test)]
#[path = "tests/survey.rs"]
mod tests;
