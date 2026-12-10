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
    repository: &RequestRepository,
    bookmarks: &[&PushedBookmarkSummary],
    metadata: &StackMetadata,
    api: &dyn GitLabMergeRequests,
) -> GitLabSyncReport {
    let mut report = GitLabSyncReport::default();
    for bookmark in bookmarks {
        match sync_bookmark_merge_request(repository, bookmark, metadata, api).await {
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
    repository: &RequestRepository,
    bookmark: &PushedBookmarkSummary,
    metadata: &StackMetadata,
    api: &dyn GitLabMergeRequests,
) -> Result<Option<u64>, SyncMergeRequestError> {
    let Some(merge_request) = api
        .open_merge_request_for_branch(&repository.slug, &bookmark.branch)
        .await?
    else {
        return Ok(None);
    };
    let update = merge_request_update(&merge_request, bookmark, repository, metadata)?;
    if update == GitLabMergeRequestUpdate::default() {
        return Ok(None);
    }

    api.update_merge_request(&repository.slug, merge_request.iid, &update)
        .await?;
    Ok(Some(merge_request.iid))
}

fn merge_request_update(
    merge_request: &GitLabMergeRequest,
    bookmark: &PushedBookmarkSummary,
    repository: &RequestRepository,
    metadata: &StackMetadata,
) -> Result<GitLabMergeRequestUpdate, SyncMergeRequestError> {
    let title_and_body = bookmark
        .pull_request_description
        .as_deref()
        .map(pull_request_description_from_text)
        .transpose()
        .map_err(|error| SyncMergeRequestError::Description(Box::new(error)))?;
    let title = title_and_body.as_ref().map(|(title, _)| title.as_str());
    let base = bookmark.pull_request_base.as_deref();
    let existing_body = merge_request.description.as_deref().unwrap_or_default();
    let body = title_and_body
        .as_ref()
        .map_or(existing_body, |(_, body)| body);
    let mut current = merge_request.pull_request_record(&repository.https_url());
    if let Some(title) = title {
        current.title = title.to_owned();
    }
    if let Some(base) = base {
        current.base_branch = base.to_owned();
    }
    let has_stack_metadata = metadata.nodes.iter().any(|node| {
        (node.branch == current.head_branch
            && node.pull_request == Some(current.number)
            && node.parent_branch.is_some())
            || (node.parent_branch.as_deref() == Some(current.head_branch.as_str())
                && node.parent_pull_request == Some(current.number))
            || (node.branch == current.base_branch && node.pull_request.is_some())
    });
    let description = if has_stack_metadata {
        let projected =
            upsert_stack_metadata_pull_requests(std::slice::from_ref(&current), metadata);
        plan_stack_description_edit(repository, &projected, &current, body)
            .map(|edit| edit.description)
    } else {
        Some(pull_request_body_preserving_stack_context(
            body,
            existing_body,
        ))
    };
    Ok(merge_request.metadata_update(title, description.as_deref(), base))
}
