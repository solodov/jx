use std::time::Duration;

use async_trait::async_trait;
use reqwest::{
    header::HeaderValue, redirect::Policy, Client, Method, RequestBuilder, Response, StatusCode,
    Url,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::repository::{RuntimeEnvironment, TokenReadError, TokenSource};

pub(crate) const API_HOST: &str = "gitlab.com";

/// Reads and updates existing merge requests without owning sync decisions.
#[async_trait]
pub(crate) trait GitLabMergeRequests: Send + Sync {
    async fn open_merge_request_for_branch(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<Option<GitLabMergeRequest>, GitLabError>;

    async fn update_merge_request(
        &self,
        project: &str,
        iid: u64,
        update: &GitLabMergeRequestUpdate,
    ) -> Result<(), GitLabError>;
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct GitLabMergeRequest {
    pub(crate) iid: u64,
    pub(crate) title: String,
    pub(crate) description: Option<String>,
    pub(crate) target_branch: String,
    pub(crate) source_branch: String,
    pub(crate) source_project_id: Option<u64>,
    pub(crate) target_project_id: u64,
    pub(crate) state: String,
    #[serde(default)]
    pub(crate) draft: bool,
}

impl GitLabMergeRequest {
    /// Compares fields while preserving GitLab's draft title marker.
    pub(crate) fn metadata_update(
        &self,
        title_and_body: Option<(&str, &str)>,
        base: Option<&str>,
    ) -> GitLabMergeRequestUpdate {
        let mut update = GitLabMergeRequestUpdate::default();
        if let Some((title, body)) = title_and_body {
            let title = if self.draft && !has_draft_prefix(title) {
                format!("Draft: {title}")
            } else {
                title.to_owned()
            };
            if self.title != title {
                update.title = Some(title);
            }
            if self.description.as_deref().unwrap_or_default() != body {
                update.description = Some(body.to_owned());
            }
        }
        if let Some(base) = base {
            if self.target_branch != base {
                update.target_branch = Some(base.to_owned());
            }
        }
        update
    }
}

fn has_draft_prefix(title: &str) -> bool {
    let title = title.to_ascii_lowercase();
    ["draft:", "[draft]", "(draft)", "wip:", "[wip]", "(wip)"]
        .iter()
        .any(|prefix| title.starts_with(prefix))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct GitLabMergeRequestCreate {
    pub(crate) source_branch: String,
    pub(crate) target_branch: String,
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) remove_source_branch: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GitLabPublishAction {
    Created,
    Updated,
    Unchanged,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct GitLabMergeRequestUpdate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) target_branch: Option<String>,
}

#[derive(Debug, Error)]
pub(crate) enum GitLabError {
    #[error("Set JX_GITLAB_TOKEN to a GitLab.com personal access token with api scope.")]
    MissingToken,
    #[error("JX_GITLAB_TOKEN is not a valid HTTP header value.")]
    InvalidToken,
    #[error(transparent)]
    Token(#[from] TokenReadError),
    #[error(
        "GitLab.com denied access (HTTP {0}). Check the token's api scope and project permissions."
    )]
    AccessDenied(StatusCode),
    #[error("GitLab.com returned HTTP {0}.")]
    UnexpectedStatus(StatusCode),
    #[error("GitLab.com request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("Could not load open GitLab merge requests: {message}")]
    OpenRequestGraphQl { message: String },
    #[error("GitLab pagination ended before all merge requests were loaded: {0}")]
    OpenRequestPagination(&'static str),
    #[error(
        "Multiple open merge requests match branch `{branch}`; none were updated for that branch."
    )]
    AmbiguousBranch { branch: String },
}

pub(crate) struct GitLabClient {
    http: Client,
    token: HeaderValue,
}

impl GitLabClient {
    /// Loads the GitLab token for requests to GitLab.com only.
    pub(crate) fn from_environment(environment: &RuntimeEnvironment) -> Result<Self, GitLabError> {
        let token = TokenSource::discover_gitlab(environment)
            .token(environment)?
            .ok_or(GitLabError::MissingToken)?;
        let mut token =
            HeaderValue::from_str(token.trim()).map_err(|_| GitLabError::InvalidToken)?;
        token.set_sensitive(true);
        let http = Client::builder()
            .https_only(true)
            // PRIVATE-TOKEN is a custom header. Never forward it through redirects.
            .redirect(Policy::none())
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("jx/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { http, token })
    }

    /// Resolves the account used to name new bookmarks.
    pub(crate) async fn authenticated_username(&self) -> Result<String, GitLabError> {
        #[derive(Deserialize)]
        struct Account {
            username: String,
        }

        let url =
            Url::parse(&format!("https://{API_HOST}/api/v4/user")).expect("valid GitLab API URL");
        let account: Account = self
            .send(self.request(Method::GET, url))
            .await?
            .json()
            .await?;
        Ok(account.username)
    }

    /// Verifies a proposed target branch before any branches are pushed.
    pub(crate) async fn branch_exists(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<bool, GitLabError> {
        let mut url = project_api_url(project);
        url.path_segments_mut()
            .expect("GitLab API URL has path segments")
            .extend(["repository", "branches", branch]);
        match self.send(self.request(Method::GET, url)).await {
            Ok(_) => Ok(true),
            Err(GitLabError::UnexpectedStatus(StatusCode::NOT_FOUND)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Creates a missing merge request or updates only fields that differ.
    pub(crate) async fn publish_merge_request(
        &self,
        project: &str,
        create: &GitLabMergeRequestCreate,
        existing: Option<GitLabMergeRequest>,
    ) -> Result<(GitLabPublishAction, GitLabMergeRequest), GitLabError> {
        let Some(mut request) = existing else {
            let url = project_merge_requests_url(project);
            let request = self
                .send(self.request(Method::POST, url).json(create))
                .await?
                .json()
                .await?;
            return Ok((GitLabPublishAction::Created, request));
        };

        let update = request.metadata_update(
            Some((&create.title, &create.description)),
            Some(&create.target_branch),
        );
        if update == GitLabMergeRequestUpdate::default() {
            return Ok((GitLabPublishAction::Unchanged, request));
        }
        self.update_merge_request(project, request.iid, &update)
            .await?;
        if let Some(title) = update.title {
            request.title = title;
        }
        if let Some(description) = update.description {
            request.description = Some(description);
        }
        if let Some(target_branch) = update.target_branch {
            request.target_branch = target_branch;
        }
        Ok((GitLabPublishAction::Updated, request))
    }

    pub(super) fn request(&self, method: Method, url: Url) -> RequestBuilder {
        self.http
            .request(method, url)
            .header("private-token", self.token.clone())
    }

    pub(super) async fn send(&self, request: RequestBuilder) -> Result<Response, GitLabError> {
        let response = request.send().await?;
        match response.status() {
            status if status.is_success() => Ok(response),
            status @ (StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
                Err(GitLabError::AccessDenied(status))
            }
            status => Err(GitLabError::UnexpectedStatus(status)),
        }
    }
}

#[async_trait]
impl GitLabMergeRequests for GitLabClient {
    async fn open_merge_request_for_branch(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<Option<GitLabMergeRequest>, GitLabError> {
        let mut found = None;
        let mut page = 1;
        loop {
            let url = open_merge_requests_url(project, branch, page);
            let batch: Vec<GitLabMergeRequest> = self
                .send(self.request(Method::GET, url))
                .await?
                .json()
                .await?;
            let last_page = batch.len() < MERGE_REQUESTS_PER_PAGE;

            for request in batch
                .into_iter()
                .filter(|request| matches_bookmark(request, branch))
            {
                if found.is_some() {
                    return Err(GitLabError::AmbiguousBranch {
                        branch: branch.to_owned(),
                    });
                }
                found = Some(request);
            }
            if last_page {
                return Ok(found);
            }
            page += 1;
        }
    }

    async fn update_merge_request(
        &self,
        project: &str,
        iid: u64,
        update: &GitLabMergeRequestUpdate,
    ) -> Result<(), GitLabError> {
        let mut url = project_merge_requests_url(project);
        url.path_segments_mut()
            .expect("GitLab API URL has path segments")
            .push(&iid.to_string());
        self.send(self.request(Method::PUT, url).json(update))
            .await?;
        Ok(())
    }
}

pub(super) const MERGE_REQUESTS_PER_PAGE: usize = 100;

fn open_merge_requests_url(project: &str, branch: &str, page: usize) -> Url {
    let mut url = project_merge_requests_url(project);
    url.query_pairs_mut()
        .append_pair("scope", "all")
        .append_pair("state", "opened")
        .append_pair("source_branch", branch)
        .append_pair("per_page", &MERGE_REQUESTS_PER_PAGE.to_string())
        .append_pair("page", &page.to_string());
    url
}

pub(super) fn project_merge_requests_url(project: &str) -> Url {
    let mut url = project_api_url(project);
    url.path_segments_mut()
        .expect("GitLab API URL has path segments")
        .push("merge_requests");
    url
}

fn project_api_url(project: &str) -> Url {
    let mut url =
        Url::parse(&format!("https://{API_HOST}/api/v4/projects")).expect("valid GitLab API URL");
    url.path_segments_mut()
        .expect("GitLab API URL has path segments")
        .push(project);
    url
}

fn matches_bookmark(request: &GitLabMergeRequest, branch: &str) -> bool {
    request.state == "opened"
        && request.source_branch == branch
        && request.source_project_id == Some(request.target_project_id)
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
