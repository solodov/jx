use super::*;
use crate::domain::{should_change_request_readiness, RequestReadinessError};

impl GitLabClient {
    /// Changes readiness through GitLab's title marker, leaving every other field alone.
    pub(crate) async fn set_owned_merge_request_draft_state(
        &self,
        project: &str,
        iid: u64,
        draft: bool,
    ) -> Result<bool, GitLabError> {
        let (viewer, target) = futures::try_join!(
            self.authenticated_username(),
            self.merge_request_status(project, iid),
        )?;
        let target = target
            .filter(|target| target.merge_request.iid == iid)
            .ok_or(RequestReadinessError::NotOpen)?;
        let request = &target.merge_request;
        if !should_change_request_readiness(
            request.state == "opened",
            target.author.as_ref().map(|user| user.username.as_str()),
            &viewer,
            request.draft,
            draft,
        )? {
            return Ok(false);
        }
        let updated: GitLabMergeRequest = self
            .send_merge_request_update(project, iid, &draft_state_update(&request.title, draft)?)
            .await?
            .json()
            .await?;
        if updated.iid != iid || updated.state != "opened" || updated.draft != draft {
            return Err(RequestReadinessError::Unconfirmed.into());
        }
        Ok(true)
    }
}

fn draft_state_update(
    title: &str,
    draft: bool,
) -> Result<GitLabMergeRequestUpdate, RequestReadinessError> {
    let title = merge_request_title(title, draft);
    if title.trim().is_empty() {
        return Err(RequestReadinessError::EmptyTitle);
    }
    Ok(GitLabMergeRequestUpdate {
        title: Some(title),
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "tests/readiness.rs"]
mod tests;
