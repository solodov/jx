use super::*;

/// Git results for one confirmed request, in the original publish order.
pub(super) struct PublishedBranch {
    pub(super) bookmark: BookmarkUpdate,
    pub(super) push: PushOutcome,
}

/// Creates and pushes only confirmed bookmarks before either backend writes pull requests.
pub(super) fn push_confirmed_bookmarks(
    workspace_root: &Path,
    targets: &[(String, String)],
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    span: &mut PerfSpan,
) -> Result<Vec<PublishedBranch>, CommandError> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    check_interrupted()?;
    progress.status("Creating bookmarks…");
    let updates = span.measure(
        "ensure_bookmarks",
        [perf_attr("bookmark_count", targets.len())],
        || services.ensure_bookmarks(workspace_root, targets),
    )?;
    let branches = targets
        .iter()
        .map(|(branch, _)| branch.clone())
        .collect::<Vec<_>>();
    if updates.iter().map(|update| &update.branch).ne(&branches) {
        return Err(CommandError::PublishGitOutcomeMismatch {
            operation: "bookmark creation",
        });
    }

    check_interrupted()?;
    progress.status("Pushing branches…");
    let step = span.start_step(
        "push_bookmarks",
        [perf_attr("branch_count", branches.len())],
    );
    let pushed = services.push_bookmarks_with_metrics(workspace_root, &branches);
    span.finish_step(
        step,
        push_bookmarks_result_attrs(&pushed),
        pushed.as_ref().err(),
    );
    let pushed = pushed?;
    record_push_bookmarks_metrics(span, &pushed.metrics);
    if pushed
        .outcomes
        .iter()
        .map(|outcome| &outcome.branch)
        .ne(&branches)
    {
        return Err(CommandError::PublishGitOutcomeMismatch { operation: "push" });
    }

    Ok(updates
        .into_iter()
        .zip(pushed.outcomes)
        .map(|(bookmark, push)| PublishedBranch { bookmark, push })
        .collect())
}

/// A metadata-only publish has an existing request for each branch and no pushed changes.
pub(super) fn metadata_only(branches: &[PublishedBranch], all_requests_exist: bool) -> bool {
    !branches.is_empty()
        && all_requests_exist
        && branches
            .iter()
            .all(|branch| branch.push.pushed_refs == 0 && branch.push.pushed_commits.is_empty())
}
