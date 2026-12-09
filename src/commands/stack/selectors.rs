use super::*;

/// Replaces cached PR numbers with current local commit IDs, leaving other jj selectors intact.
pub(in crate::commands) fn resolve_stack_publish_revisions(
    repository_root: &Path,
    workspace_root: &Path,
    repository: &RequestRepository,
    services: &dyn CommandServices,
    revisions: &[String],
) -> Result<Vec<String>, CommandError> {
    if !revisions
        .iter()
        .any(|revision| pull_request_number(revision).is_some())
    {
        return Ok(revisions.to_vec());
    }

    let metadata =
        read_origin_stack_metadata(repository_root, repository, StackMetadataTrust::Verified)?;
    revisions
        .iter()
        .map(|revision| {
            let Some(number) = pull_request_number(revision) else {
                return Ok(revision.clone());
            };
            let branches = metadata
                .nodes
                .iter()
                .filter(|node| node.pull_request == Some(number))
                .map(|node| node.branch.as_str())
                .collect::<BTreeSet<_>>();
            let Some(branch) = branches.first() else {
                return Ok(revision.clone());
            };
            if branches.len() > 1 {
                return Err(CommandError::Usage(clap::Error::raw(
                    clap::error::ErrorKind::InvalidValue,
                    format!(
                        "PR {number} is associated with multiple local bookmarks: {}; select a bookmark explicitly",
                        branches.into_iter().collect::<Vec<_>>().join(", "),
                    ),
                )));
            }
            services
                .local_bookmark_commit_id(workspace_root, branch)
                .map_err(CommandError::from)
        })
        .collect()
}

fn pull_request_number(revision: &str) -> Option<u64> {
    let revision = revision.trim();
    revision
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| revision.parse().ok())
        .flatten()
}

/// Maps readiness flags to the published changes. Explicit revsets override bare flags.
pub(super) fn stack_readiness_by_index(
    facts: &StackPublishFacts,
    request: &StackPublishRequest,
    intent_indexes: &BTreeSet<usize>,
    mut load_selection: impl FnMut(&str) -> Result<StackPublishFacts, CommandError>,
) -> Result<BTreeMap<usize, PullRequestReadiness>, CommandError> {
    let ready_all = readiness_selects_all(&request.ready);
    let draft_all = readiness_selects_all(&request.draft);
    if ready_all && draft_all {
        return Err(readiness_usage_error(
            "--ready and --draft cannot both target the entire published stack",
        ));
    }

    let ready_indexes = resolve_readiness_indexes(facts, &request.ready, &mut load_selection)?;
    let draft_indexes = resolve_readiness_indexes(facts, &request.draft, &mut load_selection)?;
    let overlap = ready_indexes
        .intersection(&draft_indexes)
        .copied()
        .collect::<Vec<_>>();
    if !overlap.is_empty() {
        return Err(readiness_usage_error(format!(
            "--ready and --draft selectors overlap on {}",
            stack_publish_index_summary(facts, &overlap),
        )));
    }

    let mut readiness = BTreeMap::new();
    if ready_all {
        for index in intent_indexes {
            readiness.insert(*index, PullRequestReadiness::Ready);
        }
    } else if draft_all {
        for index in intent_indexes {
            readiness.insert(*index, PullRequestReadiness::Draft);
        }
    }
    for index in ready_indexes {
        readiness.insert(index, PullRequestReadiness::Ready);
    }
    for index in draft_indexes {
        readiness.insert(index, PullRequestReadiness::Draft);
    }
    Ok(readiness)
}

/// Checks for a flag without a revset, which uses the normal publish intent scope.
pub(super) fn readiness_selects_all(selectors: &[StackPublishReadinessSelector]) -> bool {
    selectors
        .iter()
        .any(|selector| matches!(selector, StackPublishReadinessSelector::All))
}

fn resolve_readiness_indexes(
    facts: &StackPublishFacts,
    selectors: &[StackPublishReadinessSelector],
    load_selection: &mut impl FnMut(&str) -> Result<StackPublishFacts, CommandError>,
) -> Result<BTreeSet<usize>, CommandError> {
    let mut indexes = BTreeSet::new();
    for selector in selectors {
        let StackPublishReadinessSelector::Revisions(revisions) = selector else {
            continue;
        };
        let selected =
            resolve_readiness_revision_indexes(facts, revisions, load_selection(revisions)?)?;
        indexes.extend(selected);
    }
    Ok(indexes)
}

fn resolve_readiness_revision_indexes(
    facts: &StackPublishFacts,
    revisions: &str,
    selector_facts: StackPublishFacts,
) -> Result<Vec<usize>, CommandError> {
    let indexes_by_change = facts
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.workspace.target_change.change_id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    let published = facts
        .publish_indexes
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let mut indexes = Vec::new();
    let mut outside = Vec::new();

    for selector_index in selector_facts.publish_indexes {
        let change_id = selector_facts.nodes[selector_index]
            .workspace
            .target_change
            .change_id
            .as_str();
        match indexes_by_change.get(change_id).copied() {
            Some(index) if published.contains(&index) => indexes.push(index),
            Some(index) => outside.push(index),
            None => {
                return Err(readiness_usage_error(format!(
                    "readiness selector `{revisions}` resolved outside the published stack"
                )));
            }
        }
    }

    if !outside.is_empty() {
        return Err(readiness_usage_error(format!(
            "readiness selector `{revisions}` targeted unpublished revisions {}; add matching -r selectors or narrow the readiness selector",
            stack_publish_index_summary(facts, &outside),
        )));
    }
    Ok(indexes)
}

fn readiness_usage_error(message: impl Into<String>) -> CommandError {
    CommandError::Usage(clap::Error::raw(ErrorKind::ValueValidation, message.into()))
}
