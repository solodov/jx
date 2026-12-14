//! Batched, read-only GitLab.com open merge request listing.

use std::collections::{BTreeMap, BTreeSet};

use futures::{channel::mpsc, future, pin_mut, stream, SinkExt, Stream, StreamExt, TryStreamExt};
use reqwest::{Method, RequestBuilder, Url};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{
    client::{GitLabClient, GitLabError, API_HOST},
    status::{GitLabApproval, GitLabApprovals, GitLabPersonalDetail},
};

impl GitLabClient {
    /// Loads all status fields in one cursor page, without a separate detail request.
    pub(crate) async fn open_request_page(
        &self,
        project: &str,
        cursor: Option<&str>,
    ) -> Result<OpenRequestPage<GitLabOpenRequest>, GitLabError> {
        let page = self
            .load_open_request_page(OPEN_REQUEST_SERIAL_QUERY, ListVariables { project, cursor })
            .await?;
        Ok(OpenRequestPage {
            nodes: page
                .nodes
                .into_iter()
                .map(|node: Option<OpenRequestDetail>| node.and_then(OpenRequestDetail::into_open))
                .collect(),
            page_info: page.page_info,
        })
    }

    /// Lists the IDs of the open, non-draft requests on one page.
    pub(crate) async fn open_request_ids(
        &self,
        project: &str,
        cursor: Option<&str>,
    ) -> Result<OpenRequestIdPage, GitLabError> {
        self.load_open_request_page(OPEN_REQUEST_IDS_QUERY, ListVariables { project, cursor })
            .await
    }

    /// Fetches one project-scoped batch by IID and keeps requests still open and ready.
    pub(crate) async fn open_request_details(
        &self,
        project: &str,
        ids: &[u64],
        coverage: OpenRequestDetailCoverage,
    ) -> Result<Vec<GitLabOpenRequest>, GitLabError> {
        let variables = DetailVariables {
            project,
            iids: ids.iter().map(u64::to_string).collect(),
        };
        let page = self
            .load_open_request_page(OPEN_REQUEST_DETAILS_QUERY, variables)
            .await?;
        checked_open_requests(page, ids, coverage)
    }

    /// Uses small, bounded batches to stay below GitLab's GraphQL complexity ceiling.
    pub(super) async fn batched_personal_details(
        &self,
        project: &str,
        ids: &[u64],
    ) -> Result<Vec<GitLabPersonalDetail>, GitLabError> {
        let ids = ids
            .chunks(PERSONAL_BATCH_SIZE)
            .map(<[u64]>::to_vec)
            .collect::<Vec<_>>();
        let batches = stream::iter(ids.into_iter().map(|batch| async move {
            let page = self
                .load_open_request_page(
                    PERSONAL_REQUEST_DETAILS_QUERY,
                    DetailVariables {
                        project,
                        iids: batch.iter().map(u64::to_string).collect(),
                    },
                )
                .await?;
            checked_request_details(page, &batch, OpenRequestDetailCoverage::Exact)?
                .into_iter()
                .map(|detail| detail.into_personal(project))
                .collect::<Result<Vec<_>, _>>()
        }))
        .buffer_unordered(DETAIL_BATCH_CONCURRENCY);
        batches.try_concat().await
    }

    async fn load_open_request_page<T: DeserializeOwned>(
        &self,
        query: &'static str,
        variables: impl Serialize,
    ) -> Result<OpenRequestPage<T>, GitLabError> {
        let response: OpenRequestResponse<T> = self
            .send(self.open_request_query(query, variables))
            .await?
            .json()
            .await?;
        response.into_page()
    }

    fn open_request_query(&self, query: &'static str, variables: impl Serialize) -> RequestBuilder {
        let url = Url::parse(&format!("https://{API_HOST}/api/graphql")).expect("valid GitLab URL");
        self.request(Method::POST, url)
            .json(&OpenRequestQuery { query, variables })
    }
}

/// Collects full serial pages, omitting duplicate IIDs and rejecting invalid cursors.
pub(crate) async fn collect_open_request_pages(
    fetch_page: impl AsyncFn(
        usize,
        Option<&str>,
    ) -> Result<OpenRequestPage<GitLabOpenRequest>, GitLabError>,
) -> Result<Vec<GitLabOpenRequest>, GitLabError> {
    list_pages(fetch_page, |request| request.iid)
        .map_ok(|(_, requests)| requests)
        .try_concat()
        .await
}

pub(super) const OPEN_REQUEST_DETAIL_BATCH_SIZE: usize = 100;
pub(super) const DETAIL_BATCH_CONCURRENCY: usize = 3;
const PERSONAL_BATCH_SIZE: usize = 25;

#[derive(Clone, Copy)]
pub(crate) enum OpenRequestDetailCoverage {
    Exact,
    /// A candidate from a separate listing may have been deleted or lost visibility.
    Available,
}

/// Pipelines serial ID listing with bounded parallel detail batches, preserving listing order.
pub(crate) async fn collect_open_requests(
    fetch_ids: impl AsyncFn(usize, Option<&str>) -> Result<OpenRequestIdPage, GitLabError>,
    fetch_details: impl AsyncFn(usize, &[u64]) -> Result<Vec<GitLabOpenRequest>, GitLabError>,
) -> Result<Vec<GitLabOpenRequest>, GitLabError> {
    // Let the listing get one page ahead even while all the detail slots are busy.
    let (mut send, receive) = mpsc::channel(0);
    let listing = async {
        let pages = list_pages(fetch_ids, |node| node.iid);
        pin_mut!(pages);
        while let Some((page, nodes)) = pages.try_next().await? {
            if !nodes.is_empty() {
                let ids = nodes.into_iter().map(|node| node.iid).collect::<Vec<_>>();
                if send.send((page, ids)).await.is_err() {
                    break; // A failed detail request stopped the consumer.
                }
            }
        }
        drop(send);
        Ok::<(), GitLabError>(())
    };
    let details = receive
        .map(|(page, ids): (usize, Vec<u64>)| {
            let fetch_details = &fetch_details;
            async move { Ok((page, fetch_details(page, &ids).await?)) }
        })
        .buffer_unordered(DETAIL_BATCH_CONCURRENCY)
        .try_collect::<Vec<_>>();
    let (_, mut batches) = future::try_join(listing, details).await?;
    batches.sort_unstable_by_key(|(page, _)| *page);
    Ok(batches
        .into_iter()
        .flat_map(|(_, requests)| requests)
        .collect())
}

/// Streams unique rows per page and checks cursor progress for both loading strategies.
fn list_pages<T>(
    fetch_page: impl AsyncFn(usize, Option<&str>) -> Result<OpenRequestPage<T>, GitLabError>,
    iid: impl Fn(&T) -> u64,
) -> impl Stream<Item = Result<(usize, Vec<T>), GitLabError>> {
    stream::try_unfold(
        (Some(Listing::default()), fetch_page, iid),
        |(listing, fetch_page, iid)| async move {
            let Some(mut listing) = listing else {
                return Ok(None);
            };
            let page_number = listing.page_number + 1;
            let page = fetch_page(page_number, listing.cursor.as_deref()).await?;
            let nodes = page
                .nodes
                .into_iter()
                .flatten()
                .filter(|node| listing.seen_ids.insert(iid(node)))
                .collect::<Vec<_>>();
            let next = if page.page_info.has_next_page {
                let cursor = page
                    .page_info
                    .end_cursor
                    .filter(|cursor| !cursor.is_empty())
                    .ok_or(GitLabError::OpenRequestPagination(
                        "missing next page cursor",
                    ))?;
                if !listing.seen_cursors.insert(cursor.clone()) {
                    return Err(GitLabError::OpenRequestPagination(
                        "repeated next page cursor",
                    ));
                }
                listing.cursor = Some(cursor);
                listing.page_number = page_number;
                Some(listing)
            } else {
                None
            };
            Ok(Some(((page_number, nodes), (next, fetch_page, iid))))
        },
    )
}

#[derive(Default)]
struct Listing {
    page_number: usize,
    cursor: Option<String>,
    seen_ids: BTreeSet<u64>,
    seen_cursors: BTreeSet<String>,
}

/// Rejects incomplete batches, but omits requests that are no longer open and ready for review.
fn checked_open_requests(
    page: OpenRequestPage<OpenRequestDetail>,
    ids: &[u64],
    coverage: OpenRequestDetailCoverage,
) -> Result<Vec<GitLabOpenRequest>, GitLabError> {
    Ok(checked_request_details(page, ids, coverage)?
        .into_iter()
        .filter_map(OpenRequestDetail::into_open)
        .collect())
}

/// Rejects unexpected IDs and returns verified rows in the caller's order.
fn checked_request_details(
    page: OpenRequestPage<OpenRequestDetail>,
    ids: &[u64],
    coverage: OpenRequestDetailCoverage,
) -> Result<Vec<OpenRequestDetail>, GitLabError> {
    if page.page_info.has_next_page {
        return Err(GitLabError::OpenRequestPagination(
            "detail batch was paginated",
        ));
    }
    let expected: BTreeSet<_> = ids.iter().copied().collect();
    let mut by_id = BTreeMap::new();
    for node in page.nodes.into_iter().flatten() {
        if !expected.contains(&node.request.iid) {
            return Err(GitLabError::OpenRequestPagination(
                "detail batch returned an unexpected IID",
            ));
        }
        if by_id.insert(node.request.iid, node).is_some() {
            return Err(GitLabError::OpenRequestPagination(
                "detail batch returned duplicate IIDs",
            ));
        }
    }
    if matches!(coverage, OpenRequestDetailCoverage::Exact) && by_id.len() != ids.len() {
        return Err(GitLabError::OpenRequestPagination(
            "detail batch did not return every requested IID",
        ));
    }
    Ok(ids.iter().filter_map(|id| by_id.remove(id)).collect())
}

#[derive(Serialize)]
struct OpenRequestQuery<V> {
    query: &'static str,
    variables: V,
}

#[derive(Serialize)]
struct ListVariables<'a> {
    project: &'a str,
    cursor: Option<&'a str>,
}

#[derive(Serialize)]
struct DetailVariables<'a> {
    project: &'a str,
    iids: Vec<String>,
}

const OPEN_REQUEST_IDS_QUERY: &str = r#"
query($project: ID!, $cursor: String) {
  project(fullPath: $project) {
    mergeRequests(state: opened, draft: false, first: 100, after: $cursor) {
      pageInfo { hasNextPage endCursor }
      nodes { iid }
    }
  }
}
"#;

macro_rules! full_request_query {
    ($variables:literal, $arguments:literal, $first:literal, $extra:literal, $roster:literal) => {
        concat!(
            "query($project: ID!, ",
            $variables,
            r#") {
  project(fullPath: $project) {
    mergeRequests("#,
            $arguments,
            ", first: ",
            $first,
            r#") {
      pageInfo { hasNextPage endCursor }
      nodes {
        iid title sourceBranch targetBranch draft createdAt state diffHeadSha
        sourceProject { fullPath }
        author { username name }
        headPipeline { status }
        approved approvalsRequired detailedMergeStatus "#,
            $extra,
            r#"
        reviewers(first: 20) { nodes { username name } "#,
            $roster,
            r#" }
        approvedBy(first: 20) { nodes { username name } "#,
            $roster,
            r#" }
      }
    }
  }
}"#
        )
    };
}

const OPEN_REQUEST_SERIAL_QUERY: &str = full_request_query!(
    "$cursor: String",
    "state: opened, draft: false, after: $cursor",
    "100",
    "",
    ""
);
const OPEN_REQUEST_DETAILS_QUERY: &str = full_request_query!(
    "$iids: [String!]!",
    "state: all, iids: $iids",
    "100",
    "",
    ""
);
const PERSONAL_REQUEST_DETAILS_QUERY: &str = full_request_query!(
    "$iids: [String!]!",
    "state: all, iids: $iids",
    "25",
    "approvalsLeft",
    "pageInfo { hasNextPage }"
);

#[derive(Deserialize)]
struct OpenRequestResponse<T> {
    data: Option<OpenRequestData<T>>,
    #[serde(default)]
    errors: Vec<OpenRequestError>,
}

impl<T> OpenRequestResponse<T> {
    fn into_page(self) -> Result<OpenRequestPage<T>, GitLabError> {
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
struct OpenRequestData<T> {
    project: Option<OpenRequestProject<T>>,
}

#[derive(Deserialize)]
struct OpenRequestProject<T> {
    #[serde(rename = "mergeRequests")]
    merge_requests: Option<OpenRequestPage<T>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenRequestPage<T> {
    nodes: Vec<Option<T>>,
    page_info: PageInfo,
}

impl<T> OpenRequestPage<T> {
    /// Counts non-null results returned on this page before cross-page de-duplication.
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

pub(crate) type OpenRequestIdPage = OpenRequestPage<OpenRequestId>;

#[derive(Deserialize)]
pub(crate) struct OpenRequestId {
    #[serde(deserialize_with = "deserialize_iid")]
    iid: u64,
}

#[derive(Deserialize)]
struct OpenRequestDetail {
    state: OpenRequestState,
    #[serde(flatten)]
    request: GitLabOpenRequest,
}

impl OpenRequestDetail {
    fn into_open(self) -> Option<GitLabOpenRequest> {
        (self.state == OpenRequestState::Opened && !self.request.draft).then_some(self.request)
    }

    fn into_personal(self, project: &str) -> Result<GitLabPersonalDetail, GitLabError> {
        let request = self.request;
        let reviewers = complete_roster(request.reviewers)?;
        let approved_by = complete_roster(request.approved_by)?;
        let same_project = request
            .source_project
            .is_some_and(|source| source.full_path == project);
        let state = match self.state {
            OpenRequestState::Opened => "opened",
            OpenRequestState::Merged => "merged",
            OpenRequestState::Closed => "closed",
            OpenRequestState::Locked => "locked",
        };
        let approvals = (state == "opened"
            && request.approvals_required.is_some()
            && request.approvals_left.is_some())
        .then(|| GitLabApprovals {
            approved: request.approved,
            approvals_required: request.approvals_required,
            approvals_left: request.approvals_left,
            approved_by: approved_by
                .into_iter()
                .map(|user| GitLabApproval { user })
                .collect(),
        });
        if state == "opened" && approvals.is_none() {
            return Err(GitLabError::OpenRequestPagination(
                "personal details are missing approval fields",
            ));
        }
        Ok(GitLabPersonalDetail {
            iid: request.iid,
            state,
            draft: request.draft,
            same_project,
            title: request.title,
            branch: request.source_branch,
            target_branch: request.target_branch,
            pipeline_status: request.head_pipeline.map(|pipeline| pipeline.status),
            approvals,
            reviewers,
            author: request.author,
            sha: request.diff_head_sha,
            created_at: request.created_at,
            merge_status: request
                .detailed_merge_status
                .map(|status| status.to_ascii_lowercase()),
        })
    }
}

fn complete_roster(
    users: Option<OpenRequestUsers>,
) -> Result<Vec<super::status::GitLabUser>, GitLabError> {
    match users {
        Some(users)
            if users
                .page_info
                .as_ref()
                .is_some_and(|page| !page.has_next_page) =>
        {
            Ok(users.nodes)
        }
        _ => Err(GitLabError::OpenRequestPagination(
            "personal reviewer roster was incomplete",
        )),
    }
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum OpenRequestState {
    Opened,
    Merged,
    Closed,
    Locked,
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
    pub(crate) diff_head_sha: Option<String>,
    pub(crate) source_project: Option<OpenRequestSourceProject>,
    pub(crate) author: Option<super::status::GitLabUser>,
    pub(crate) head_pipeline: Option<super::status::GitLabPipeline>,
    pub(crate) approved: Option<bool>,
    pub(crate) approvals_required: Option<u64>,
    pub(crate) approvals_left: Option<u64>,
    pub(crate) detailed_merge_status: Option<String>,
    pub(crate) reviewers: Option<OpenRequestUsers>,
    pub(crate) approved_by: Option<OpenRequestUsers>,
}

#[derive(Deserialize)]
pub(crate) struct OpenRequestUsers {
    pub(crate) nodes: Vec<super::status::GitLabUser>,
    #[serde(rename = "pageInfo")]
    page_info: Option<PageInfo>,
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
