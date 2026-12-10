use super::*;

/// Reconciles descriptions only, after publication has assigned all request numbers.
pub(super) fn refresh_published_stack_descriptions(
    repository: &RequestRepository,
    metadata: &StackMetadata,
    published_branches: &[String],
    published: &BTreeMap<u64, PullRequestRecord>,
    services: &dyn CommandServices,
) -> Result<PullRequestStackPublishUpdate, CommandError> {
    let snapshot = PullRequestStackSnapshot::from_metadata(
        metadata,
        &[],
        &[],
        PullRequestStackSelection::default(),
    );
    let affected = snapshot.component_for_branches(published_branches);
    let parents = affected
        .nodes
        .iter()
        .filter_map(|node| node.parent_branch.as_deref())
        .collect::<BTreeSet<_>>();
    let repository_url = repository.https_url();
    let mut updated = PullRequestStackPublishUpdate::default();
    for node in &affected.nodes {
        check_interrupted()?;
        let Some(number) = node.pull_request_number() else {
            continue;
        };
        // A checkout that knows only this branch cannot replace an existing remote stack.
        if node.merged || (node.parent_branch.is_none() && !parents.contains(node.branch.as_str()))
        {
            continue;
        }
        let record;
        let request = if let Some(request) = published.get(&number) {
            request
        } else {
            // Context-only requests were not published. Read their descriptions after confirmation.
            let Some(mr) = services
                .gitlab_open_merge_request(&repository.slug, &node.branch)
                .map_err(publish_error)?
            else {
                continue;
            };
            record = mr.pull_request_record(&repository_url);
            &record
        };
        // A remote retarget or replacement request can make a saved edge stale.
        if request.number != number
            || request.head_branch != node.branch
            || request.base_branch != node.base_branch
        {
            continue;
        }
        let body = request.body.as_deref().unwrap_or_default();
        if let Some(edit) = domain::plan_stack_description_edit(repository, metadata, request, body)
        {
            services
                .update_gitlab_merge_request_description(
                    &edit.key.repository.slug,
                    edit.key.number,
                    edit.description,
                )
                .map_err(|error| publish_error(format!("#{number}: {error}")))?;
            updated.pull_requests.push(request.clone());
        }
    }
    Ok(updated)
}
