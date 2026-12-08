use super::*;
use gitlab::api::merge_requests as inbox;
use reqwest::Url;
use serde::Serialize;
use std::collections::BTreeMap;

/// An open MR in one instance's inbox, identified by its target project and IID.
#[derive(Debug, Serialize)]
pub(crate) struct IncomingMergeRequest {
    pub project_id: u64,
    pub project: String,
    pub iid: u64,
    pub title: String,
    pub author: String,
    pub draft: Option<bool>,
    pub web_url: String,
    pub assigned: bool,
    pub review_requested: bool,
}

impl GitLabClient {
    /// Fetches both paginated queues; one MR can match both, even when it comes from a fork.
    pub(crate) fn incoming_reviews(
        &self,
        host: &str,
        viewer: u64,
    ) -> Result<Vec<IncomingMergeRequest>, GitLabError> {
        let mut requests = BTreeMap::<_, IncomingMergeRequest>::new();
        for queue in [Queue::Assigned, Queue::ReviewRequested] {
            for raw in self.incoming_queue(queue, viewer)? {
                let row = requests
                    .entry((raw.target_project_id, raw.iid))
                    .or_insert(raw.into_review(host)?);
                match queue {
                    Queue::Assigned => row.assigned = true,
                    Queue::ReviewRequested => row.review_requested = true,
                }
            }
        }
        let mut rows = requests.into_values().collect::<Vec<_>>();
        rows.sort_by(|left, right| (&left.project, left.iid).cmp(&(&right.project, right.iid)));
        Ok(rows)
    }

    fn incoming_queue(
        &self,
        queue: Queue,
        viewer: u64,
    ) -> Result<Vec<InboxMergeRequest>, GitLabError> {
        let mut builder = inbox::MergeRequests::builder();
        builder
            .state(inbox::MergeRequestState::Opened)
            .scope(inbox::MergeRequestScope::All);
        let operation = match queue {
            Queue::Assigned => {
                builder.assignee_id(viewer);
                "list assigned merge requests"
            }
            Queue::ReviewRequested => {
                builder.reviewer(viewer);
                "list requested merge request reviews"
            }
        };
        let endpoint = builder.build().map_err(|_| invalid_endpoint(operation))?;
        api::paged(endpoint, Pagination::All)
            .query(&self.0)
            .map_err(api_error(operation))
    }
}

#[derive(Clone, Copy)]
enum Queue {
    Assigned,
    ReviewRequested,
}

#[derive(Deserialize)]
struct InboxMergeRequest {
    iid: u64,
    target_project_id: u64,
    title: String,
    author: InboxAuthor,
    draft: Option<bool>,
    work_in_progress: Option<bool>,
    web_url: String,
    state: String,
}

#[derive(Deserialize)]
struct InboxAuthor {
    username: String,
}

impl InboxMergeRequest {
    /// Uses the provider's link for display and derives its nested project without another query.
    fn into_review(self, host: &str) -> Result<IncomingMergeRequest, GitLabError> {
        let invalid =
            || GitLabError("GitLab returned an invalid merge request identity or link".to_owned());
        if self.iid == 0 || self.target_project_id == 0 || self.state != "opened" {
            return Err(invalid());
        }
        let url = Url::parse(&self.web_url).map_err(|_| invalid())?;
        // Older servers may return an HTTP browser link. Only the API transport carries the token.
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str() != Some(host)
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(invalid());
        }
        let suffix = format!("/merge_requests/{}", self.iid);
        let project = url
            .path()
            .strip_prefix('/')
            .and_then(|path| path.strip_suffix(&suffix))
            .map(|path| path.strip_suffix("/-").unwrap_or(path))
            .filter(|path| path.contains('/') && path.split('/').all(|part| !part.is_empty()))
            .ok_or_else(invalid)?;
        Ok(IncomingMergeRequest {
            project_id: self.target_project_id,
            project: project.to_owned(),
            iid: self.iid,
            title: self.title,
            author: self.author.username,
            draft: self.draft.or(self.work_in_progress),
            web_url: url.to_string(),
            assigned: false,
            review_requested: false,
        })
    }
}

#[cfg(test)]
mod tests;
