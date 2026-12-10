use super::*;
use crate::domain::{should_change_request_readiness, RequestReadinessError};

impl OctocrabGitHubClient {
    /// Checks fresh ownership and state by PR number, then changes only readiness.
    pub(crate) async fn set_owned_pull_request_draft_state(
        &self,
        repository: &GitHubRepository,
        number: u64,
        draft: bool,
    ) -> Result<bool, GitHubError> {
        let operation = "set pull request readiness";
        let number = i64::try_from(number).map_err(|_| RequestReadinessError::NotOpen)?;
        let data: ReadinessData = self
            .graphql(
                REQUEST_READINESS_QUERY,
                PullRequestIdVariables {
                    owner: &repository.owner,
                    name: &repository.name,
                    number,
                },
                operation,
            )
            .await?;
        let target = data
            .repository
            .and_then(|repository| repository.pull_request)
            .ok_or(RequestReadinessError::NotOpen)?;
        if !should_change_request_readiness(
            target.state == "OPEN",
            target.author.as_ref().map(|author| author.login.as_str()),
            &data.viewer.login,
            target.is_draft,
            draft,
        )? {
            return Ok(false);
        }
        let result = self
            .mutate_pull_request_draft_state(&target.id, draft, operation)
            .await?;
        if result.draft != draft {
            return Err(RequestReadinessError::Unconfirmed.into());
        }
        Ok(true)
    }
}

const REQUEST_READINESS_QUERY: &str = r#"
query RequestReadiness($owner: String!, $name: String!, $number: Int!) {
  viewer { login }
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) { id state isDraft author { login } }
  }
}
"#;

#[derive(Deserialize)]
struct ReadinessData {
    viewer: ReadinessUser,
    repository: Option<ReadinessRepository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadinessRepository {
    pull_request: Option<ReadinessTarget>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadinessTarget {
    id: String,
    state: String,
    is_draft: bool,
    author: Option<ReadinessUser>,
}

#[derive(Deserialize)]
struct ReadinessUser {
    login: String,
}
