use super::*;
use crate::{
    gitlab::{GitLabError, GitLabMergeRequest, GitLabMergeRequestUpdate, GitLabMergeRequests},
    jj::PushedBookmarkSummary,
};

/// Metadata updates applied before the first error, if any.
#[derive(Debug, Default, Clone)]
pub(crate) struct GitLabSyncReport {
    pub(crate) updated: Vec<u64>,
    pub(crate) error: Option<String>,
}

/// Selects tracked heads with metadata to reconcile, including unchanged heads.
pub(crate) fn gitlab_sync_bookmarks(push: &SyncPushOutcome) -> Vec<&PushedBookmarkSummary> {
    let mut excluded = push
        .skipped_conflicted_bookmarks
        .iter()
        .map(|bookmark| bookmark.branch.as_str())
        .collect::<BTreeSet<_>>();
    push.pushed
        .bookmarks
        .iter()
        .filter(|bookmark| {
            bookmark.new_short_commit_id.is_some()
                && (bookmark.pull_request_description.is_some()
                    || bookmark.pull_request_base.is_some())
                && excluded.insert(bookmark.branch.as_str())
        })
        .collect()
}

/// Reconciles existing merge requests without creating them or reporting no-op updates.
pub(crate) async fn sync_gitlab_merge_requests(
    project: &str,
    bookmarks: &[&PushedBookmarkSummary],
    api: &dyn GitLabMergeRequests,
) -> GitLabSyncReport {
    let mut report = GitLabSyncReport::default();
    for bookmark in bookmarks {
        match sync_bookmark_merge_request(project, bookmark, api).await {
            Ok(Some(iid)) => report.updated.push(iid),
            Ok(None) => {}
            Err(error) => {
                report.error = Some(format!("{}: {error}", bookmark.branch));
                break;
            }
        }
    }
    report
}

#[derive(Debug, Error)]
enum SyncMergeRequestError {
    #[error(transparent)]
    Api(#[from] GitLabError),
    #[error(transparent)]
    Description(Box<WorkflowError>),
}

async fn sync_bookmark_merge_request(
    project: &str,
    bookmark: &PushedBookmarkSummary,
    api: &dyn GitLabMergeRequests,
) -> Result<Option<u64>, SyncMergeRequestError> {
    let Some(merge_request) = api
        .open_merge_request_for_branch(project, &bookmark.branch)
        .await?
    else {
        return Ok(None);
    };
    let update = merge_request_update(&merge_request, bookmark)?;
    if update == GitLabMergeRequestUpdate::default() {
        return Ok(None);
    }

    api.update_merge_request(project, merge_request.iid, &update)
        .await?;
    Ok(Some(merge_request.iid))
}

fn merge_request_update(
    merge_request: &GitLabMergeRequest,
    bookmark: &PushedBookmarkSummary,
) -> Result<GitLabMergeRequestUpdate, SyncMergeRequestError> {
    let mut update = GitLabMergeRequestUpdate::default();
    if let Some(description) = &bookmark.pull_request_description {
        let (title, body) = pull_request_description_from_text(description)
            .map_err(|error| SyncMergeRequestError::Description(Box::new(error)))?;
        if merge_request.title != title {
            update.title = Some(title);
        }
        if merge_request.description.as_deref().unwrap_or_default() != body {
            update.description = Some(body);
        }
    }
    if let Some(base) = &bookmark.pull_request_base {
        if merge_request.target_branch != *base {
            update.target_branch = Some(base.clone());
        }
    }
    Ok(update)
}
