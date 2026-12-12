use super::{client::project_merge_requests_url, *};
use crate::domain::RequestRetirement;
use reqwest::Method;

impl GitLabClient {
    /// Reads ownership, lifecycle and the exact source ref for a close or dismissal.
    pub(crate) async fn retirement_target(
        &self,
        project: &str,
        iid: u64,
    ) -> Result<Option<RequestRetirement>, GitLabError> {
        let (viewer, status) = tokio::try_join!(
            self.authenticated_username(),
            self.merge_request_status(project, iid)
        )?;
        Ok(status
            .filter(|status| status.merge_request.iid == iid)
            .map(|status| {
                let request = status.merge_request;
                RequestRetirement {
                    branch: request.source_branch,
                    head: status.sha.unwrap_or_default(),
                    open: request.state == "opened",
                    closed: request.state == "closed",
                    merged: request.state == "merged",
                    owned: status
                        .author
                        .is_some_and(|user| user.username.eq_ignore_ascii_case(&viewer)),
                    same_repository: request.source_project_id == Some(request.target_project_id),
                }
            }))
    }

    /// Checks all authors, including forks, for open MRs that still need the branch.
    pub(crate) async fn has_open_targeting(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<bool, GitLabError> {
        let mut url = project_merge_requests_url(project);
        url.query_pairs_mut()
            .append_pair("state", "opened")
            .append_pair("target_branch", branch)
            .append_pair("per_page", "1");
        let requests: Vec<GitLabMergeRequest> = self
            .send(self.request(Method::GET, url))
            .await?
            .json()
            .await?;
        Ok(!requests.is_empty())
    }

    /// Prevents an older saved request from retiring a branch reused by another open MR.
    pub(crate) async fn has_other_open_source(
        &self,
        project: &str,
        branch: &str,
        iid: u64,
    ) -> Result<bool, GitLabError> {
        let mut url = project_merge_requests_url(project);
        url.query_pairs_mut()
            .append_pair("state", "opened")
            .append_pair("source_branch", branch)
            .append_pair("per_page", "2");
        let requests: Vec<GitLabMergeRequest> = self
            .send(self.request(Method::GET, url))
            .await?
            .json()
            .await?;
        Ok(requests.iter().any(|request| request.iid != iid))
    }

    /// Closes the selected request without editing other request fields.
    pub(crate) async fn close_stack_request(
        &self,
        project: &str,
        iid: u64,
    ) -> Result<bool, GitLabError> {
        let mut url = project_merge_requests_url(project);
        url.path_segments_mut()
            .expect("GitLab API URL supports path segments")
            .push(&iid.to_string());
        let request: GitLabMergeRequest = self
            .send(
                self.request(Method::PUT, url)
                    .json(&serde_json::json!({"state_event": "close"})),
            )
            .await?
            .json()
            .await?;
        Ok(request.iid == iid && request.state == "closed")
    }
}
