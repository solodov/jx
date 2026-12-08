use super::transport::{Transport, TransportError};
use crate::repository::{ForgeRepository, LayoutProvider, LayoutSourceConfig, RuntimeEnvironment};
use gitlab::api::{
    self,
    projects::{self, merge_requests as mr},
    users, ApiError, Pagination, Query,
};
use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
pub(crate) struct GitLabError(String);

mod inbox;
pub(crate) use inbox::IncomingMergeRequest;

/// Implements GitLab merge request operations within one instance.
pub(crate) struct GitLabClient(Transport);

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct MergeRequest {
    pub iid: u64,
    pub source_project_id: Option<u64>,
    pub target_project_id: u64,
    pub source_branch: String,
    pub target_branch: String,
    pub state: String,
    pub author: User,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct User {
    pub id: u64,
}

impl GitLabClient {
    /// Reads only the user-global token variable bound to the selected GitLab source.
    pub(crate) fn for_source(
        source: &LayoutSourceConfig,
        environment: &RuntimeEnvironment,
    ) -> Result<Self, GitLabError> {
        if source.provider != LayoutProvider::GitLab {
            return Err(GitLabError(
                "GitLab API access requires a GitLab layout source".to_owned(),
            ));
        }
        let variable = source.token_env.as_deref().ok_or_else(|| {
            GitLabError(format!(
                "Configure `token_env` for GitLab source `{}` ({}) in user-global jx config",
                source.name, source.host,
            ))
        })?;
        let token = environment
            .variable(variable)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                GitLabError(format!(
                    "Set {variable} to a GitLab API token for source `{}` ({})",
                    source.name, source.host,
                ))
            })?;
        Transport::for_host(&source.host, token)
            .map(Self)
            .map_err(|error| GitLabError(error.to_string()))
    }

    #[cfg(test)]
    pub(crate) fn for_test(address: std::net::SocketAddr) -> Self {
        Self(
            Transport::new(
                format!("http://{address}/api/v4/").parse().unwrap(),
                "test-token",
            )
            .unwrap(),
        )
    }

    /// Resolves the full namespace once; numeric project IDs scope the remaining requests.
    pub(crate) fn project_id(&self, repository: &ForgeRepository) -> Result<u64, GitLabError> {
        #[derive(Deserialize)]
        struct Project {
            id: u64,
            path_with_namespace: String,
        }
        let slug = repository.slug();
        let operation = "project lookup";
        let endpoint = projects::Project::builder()
            .project(slug.as_str())
            .build()
            .map_err(|_| invalid_endpoint(operation))?;
        let project: Project = endpoint.query(&self.0).map_err(api_error(operation))?;
        if project.id == 0 || project.path_with_namespace != slug {
            return Err(GitLabError(
                "GitLab returned an unexpected project identity".to_owned(),
            ));
        }
        Ok(project.id)
    }

    pub(crate) fn viewer_id(&self) -> Result<u64, GitLabError> {
        let operation = "viewer lookup";
        let endpoint = users::CurrentUser::builder()
            .build()
            .map_err(|_| invalid_endpoint(operation))?;
        let viewer: User = endpoint.query(&self.0).map_err(api_error(operation))?;
        if viewer.id == 0 {
            return Err(GitLabError(
                "GitLab returned an unexpected viewer identity".to_owned(),
            ));
        }
        Ok(viewer.id)
    }

    /// Finds an open request by source branch without hiding ambiguous matches or forks.
    pub(crate) fn find_open(
        &self,
        project: u64,
        branch: &str,
    ) -> Result<Option<MergeRequest>, GitLabError> {
        let operation = "find open merge request";
        let endpoint = mr::MergeRequests::builder()
            .project(project)
            .source_branch(branch)
            .state(mr::MergeRequestState::Opened)
            .scope(mr::MergeRequestScope::All)
            .build()
            .map_err(|_| invalid_endpoint(operation))?;
        let mut matches: Vec<MergeRequest> = api::paged(endpoint, Pagination::Limit(2))
            .query(&self.0)
            .map_err(api_error(operation))?;
        if matches.len() > 1 {
            return Err(GitLabError(format!(
                "More than one open merge request uses source branch `{branch}`"
            )));
        }
        Ok(matches.pop())
    }

    pub(crate) fn get(&self, project: u64, iid: u64) -> Result<MergeRequest, GitLabError> {
        let operation = "read merge request";
        let endpoint = mr::MergeRequest::builder()
            .project(project)
            .merge_request(iid)
            .build()
            .map_err(|_| invalid_endpoint(operation))?;
        endpoint.query(&self.0).map_err(api_error(operation))
    }

    /// Creates a same-project request. GitLab defaults the target project to the source project.
    pub(crate) fn create(
        &self,
        project: u64,
        branch: &str,
        target: &str,
        title: &str,
        description: &str,
    ) -> Result<MergeRequest, GitLabError> {
        let operation = "create merge request";
        let endpoint = mr::CreateMergeRequest::builder()
            .project(project)
            .source_branch(branch)
            .target_branch(target)
            .title(title)
            .description(description)
            .build()
            .map_err(|_| invalid_endpoint(operation))?;
        endpoint.query(&self.0).map_err(api_error(operation))
    }

    /// Retargets an existing request without overwriting its title, description, or draft status.
    pub(crate) fn retarget(
        &self,
        project: u64,
        iid: u64,
        target: &str,
    ) -> Result<MergeRequest, GitLabError> {
        let operation = "retarget merge request";
        let endpoint = mr::EditMergeRequest::builder()
            .project(project)
            .merge_request(iid)
            .target_branch(target)
            .build()
            .map_err(|_| invalid_endpoint(operation))?;
        endpoint.query(&self.0).map_err(api_error(operation))
    }
}

fn invalid_endpoint(operation: &'static str) -> GitLabError {
    GitLabError(format!("Could not build GitLab request: {operation}"))
}

fn api_error(operation: &'static str) -> impl FnOnce(ApiError<TransportError>) -> GitLabError {
    move |error| {
        // The SDK errors may contain response bodies or URLs supplied by the server.
        let reason = match error {
            ApiError::Client { source } => source.to_string(),
            _ => "invalid or unexpected API response".to_owned(),
        };
        GitLabError(format!("GitLab {operation} failed: {reason}"))
    }
}

#[cfg(test)]
mod tests;
