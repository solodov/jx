use super::*;
use crate::domain::RequestRetirement;

impl OctocrabGitHubClient {
    /// Reads ownership, lifecycle and the exact source ref for a close or dismissal.
    pub(crate) async fn retirement_target(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<RequestRetirement, GitHubError> {
        let (viewer, request) = tokio::try_join!(
            self.authenticated_user(),
            self.retirement_request(repo, number)
        )?;
        Ok(RequestRetirement {
            branch: request.head.branch,
            head: request.head.sha,
            open: request.state == "open",
            closed: request.state == "closed",
            merged: request.merged,
            owned: request
                .user
                .is_some_and(|user| user.login.eq_ignore_ascii_case(&viewer.login)),
            same_repository: request
                .head
                .repo
                .is_some_and(|head| head.full_name.eq_ignore_ascii_case(&repo.slug())),
        })
    }

    /// Checks all authors, including forks, for open PRs that still need the branch.
    pub(crate) async fn has_open_targeting(
        &self,
        repo: &GitHubRepository,
        branch: &str,
    ) -> Result<bool, GitHubError> {
        let page = self
            .crab
            .pulls(&repo.owner, &repo.name)
            .list()
            .state(octocrab::params::State::Open)
            .base(branch)
            .per_page(1)
            .send()
            .await
            .map_err(|error| api_error("check requests targeting branch", error))?;
        Ok(!page.items.is_empty())
    }

    /// Prevents an older saved request from retiring a branch reused by another open PR.
    pub(crate) async fn has_other_open_source(
        &self,
        repo: &GitHubRepository,
        branch: &str,
        number: u64,
    ) -> Result<bool, GitHubError> {
        let page = self
            .crab
            .pulls(&repo.owner, &repo.name)
            .list()
            .state(octocrab::params::State::Open)
            .head(format!("{}:{branch}", repo.owner))
            .per_page(2)
            .send()
            .await
            .map_err(|error| api_error("check other requests using source branch", error))?;
        Ok(page.items.iter().any(|request| request.number != number))
    }

    /// Closes the selected request without editing other request fields.
    pub(crate) async fn close_stack_request(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<bool, GitHubError> {
        let request: CloseRequest = self
            .crab
            .patch(
                format!("/repos/{}/pulls/{number}", repo.slug()),
                Some(&serde_json::json!({"state": "closed"})),
            )
            .await
            .map_err(|error| api_error("close pull request", error))?;
        Ok(request.state == "closed" && !request.merged)
    }

    async fn retirement_request(
        &self,
        repo: &GitHubRepository,
        number: u64,
    ) -> Result<CloseRequest, GitHubError> {
        self.crab
            .get(
                format!("/repos/{}/pulls/{number}", repo.slug()),
                None::<&()>,
            )
            .await
            .map_err(|error| api_error("read request to close", error))
    }
}

#[derive(Deserialize)]
struct CloseRequest {
    state: String,
    merged: bool,
    user: Option<CloseUser>,
    head: CloseHead,
}

#[derive(Deserialize)]
struct CloseUser {
    login: String,
}

#[derive(Deserialize)]
struct CloseHead {
    #[serde(rename = "ref")]
    branch: String,
    sha: String,
    repo: Option<CloseRepository>,
}

#[derive(Deserialize)]
struct CloseRepository {
    full_name: String,
}
