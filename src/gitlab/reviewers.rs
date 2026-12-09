use futures::{stream, StreamExt, TryStreamExt};
use reqwest::{Method, Url};
use serde::Deserialize;

use super::{client::project_api_url, GitLabClient, GitLabError};

/// Account data shared by project membership and merge request reviewer responses.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct GitLabReviewer {
    pub(crate) id: u64,
    pub(crate) username: String,
    pub(crate) name: Option<String>,
}

impl GitLabClient {
    /// Finds exact usernames among effective project members, including inherited access.
    pub(crate) async fn reviewer_accounts(
        &self,
        project: &str,
        usernames: &[String],
    ) -> Result<Vec<GitLabReviewer>, GitLabError> {
        let accounts = stream::iter(
            usernames
                .iter()
                .map(|username| self.reviewer_account(project, username)),
        )
        .buffer_unordered(4)
        .try_collect::<Vec<_>>()
        .await?;
        Ok(accounts.into_iter().flatten().collect())
    }

    async fn reviewer_account(
        &self,
        project: &str,
        username: &str,
    ) -> Result<Option<GitLabReviewer>, GitLabError> {
        let mut page = 1;
        loop {
            let url = project_member_search_url(project, username, page);
            let members: Vec<GitLabReviewer> = self
                .send(self.request(Method::GET, url))
                .await?
                .json()
                .await?;
            let last_page = members.len() < MEMBERS_PER_PAGE;
            if let Some(member) = exact_username(members, username) {
                return Ok(Some(member));
            }
            if last_page {
                return Ok(None);
            }
            page += 1;
        }
    }
}

const MEMBERS_PER_PAGE: usize = 100;

fn project_member_search_url(project: &str, username: &str, page: usize) -> Url {
    let mut url = project_api_url(project);
    url.path_segments_mut()
        .expect("GitLab API URL has path segments")
        .extend(["members", "all"]);
    url.query_pairs_mut()
        .append_pair("query", username)
        .append_pair("per_page", &MEMBERS_PER_PAGE.to_string())
        .append_pair("page", &page.to_string());
    url
}

fn exact_username(members: Vec<GitLabReviewer>, username: &str) -> Option<GitLabReviewer> {
    members
        .into_iter()
        .find(|member| member.username.eq_ignore_ascii_case(username))
}

#[cfg(test)]
#[path = "tests/reviewers.rs"]
mod tests;
