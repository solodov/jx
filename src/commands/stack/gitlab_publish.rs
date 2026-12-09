use std::fmt::Write as _;

use super::*;
use crate::gitlab::{
    merge_request_title, GitLabMergeRequest, GitLabMergeRequestCreate, GitLabPublishAction,
    API_HOST,
};

/// Publishes the selected GitLab changes with the same jj selection and bookmark rules as GitHub.
pub(super) fn publish(
    request: &StackPublishRequest,
    context: &LocalRepositoryContext,
    identity: &RepositoryIdentity,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    confirmer: &dyn PullRequestConfirmer,
) -> Result<CommandResult, CommandError> {
    if identity.host != API_HOST {
        return Err(publish_error(
            "Merge request publishing currently supports GitLab.com only.",
        ));
    }
    if !request.labels.is_empty()
        || !request.reviewers.is_empty()
        || !request.fixes.is_empty()
        || request.fixes_attached
    {
        return Err(stack_publish_intent_usage_error(
            "GitLab publish does not yet support label, reviewer, or fixes options",
        ));
    }
    let project = format!("{}/{}", identity.owner, identity.repo);
    let workspace_root = &context.workspace_root;
    let target = GitSyncTarget {
        workspace_root,
        slug: project.clone(),
        rebase_strategy: RepoSyncRebaseStrategy::Always,
    };
    let selection = stack_publish_selection(&request.revisions, request.apply_to_stack);
    let facts = non_empty_stack_publish_facts(services.stack_publish_facts(&target, &selection)?)?;
    let intent_indexes = stack_publish_intent_indexes(&facts, request.apply_to_stack);
    validate_stack_publish_intent(&facts, request, &intent_indexes)?;
    let readiness = stack_readiness_by_index(&facts, request, &intent_indexes, |revisions| {
        let selection = StackPublishSelection::ExplicitRevisions {
            revisions: vec![revisions.to_owned()],
        };
        Ok(services.stack_publish_facts(&target, &selection)?)
    })?;
    let task_id = match (&request.task_id, request.no_task_id) {
        (Some(task_id), _) => Some(task_id.clone()),
        (None, true) => None,
        (None, false) => read_workspace_metadata(workspace_root)?.task_id,
    };
    let task_ids = stack_publish_task_ids_by_index(&intent_indexes, task_id.as_deref());
    let metadata = read_stack_metadata(&context.repository_root)?;
    progress.status("Planning merge requests…");
    let plans = plan_merge_requests(&facts, &task_ids, &readiness, &project, services)?;
    progress.finish();

    run_repo_checks_for_slug(
        workspace_root,
        &context.config,
        &project,
        services,
        RepoCheckTrigger::PullRequest,
        &stack_publish_changed_files(&facts, &facts.publish_indexes),
    )?;
    let preview = preview(&plans);
    if !confirmer.confirm_gitlab_publish(&preview)? {
        return Ok(CommandResult::success("cancelled\n".to_owned()));
    }

    check_interrupted()?;
    progress.status("Creating bookmarks…");
    let targets = plans
        .iter()
        .map(|plan| (plan.create.source_branch.clone(), plan.commit_id.clone()))
        .collect::<Vec<_>>();
    services.ensure_bookmarks(workspace_root, &targets)?;
    check_interrupted()?;
    progress.status("Pushing branches…");
    let branches = targets
        .into_iter()
        .map(|(branch, _)| branch)
        .collect::<Vec<_>>();
    services.push_bookmarks_with_metrics(workspace_root, &branches)?;

    progress.status("Publishing merge requests…");
    let result = publish_merge_requests(
        plans,
        &project,
        &context.repository_root,
        metadata,
        services,
    );
    progress.finish();
    result
}

struct MergeRequestPlan {
    commit_id: String,
    create: GitLabMergeRequestCreate,
    existing: Option<GitLabMergeRequest>,
}

/// Builds the exact titles and target branches shown before pushing.
fn plan_merge_requests(
    facts: &StackPublishFacts,
    task_ids: &BTreeMap<usize, String>,
    readiness: &BTreeMap<usize, PullRequestReadiness>,
    project: &str,
    services: &dyn CommandServices,
) -> Result<Vec<MergeRequestPlan>, CommandError> {
    let username = services.gitlab_username().map_err(publish_error)?;
    let mut plans = Vec::new();
    let mut planned_branches = BTreeMap::new();
    let mut validated_bases = BTreeSet::new();
    for index in &facts.publish_indexes {
        check_interrupted()?;
        let workspace = &facts.nodes[*index].workspace;
        let bookmark = domain::plan_gitlab_bookmark(
            &username,
            task_ids.get(index).map(String::as_str),
            workspace,
        )?;
        let base = stack_publish_base(facts, *index, &planned_branches)
            .unwrap_or_else(|| workspace.trunk.branch.clone());
        let source = bookmark.branch;
        if source == base || planned_branches.values().any(|branch| branch == &source) {
            return Err(publish_error(format!(
                "Conflicting merge request branch `{source}`."
            )));
        }
        let (title, description) =
            domain::pull_request_description_from_text(&workspace.target_change.description)?;
        if !planned_branches.values().any(|branch| branch == &base)
            && validated_bases.insert(base.clone())
            && !services
                .gitlab_branch_exists(project, &base)
                .map_err(publish_error)?
        {
            return Err(publish_error(format!(
                "Target branch `{base}` was not found on GitLab. Publish the parent first or select it with --apply-to-stack."
            )));
        }
        let existing = services
            .gitlab_open_merge_request(project, &source)
            .map_err(publish_error)?;
        let draft = match readiness.get(index).copied().unwrap_or_default() {
            PullRequestReadiness::Preserve => existing.as_ref().is_some_and(|mr| mr.draft),
            PullRequestReadiness::Ready => false,
            PullRequestReadiness::Draft => true,
        };
        let title = merge_request_title(&title, draft);
        if title.is_empty() {
            return Err(publish_error(format!(
                "Merge request title for `{source}` is empty after removing draft markers."
            )));
        }
        planned_branches.insert(*index, source.clone());
        plans.push(MergeRequestPlan {
            commit_id: workspace.target_change.commit_id.clone(),
            create: GitLabMergeRequestCreate {
                source_branch: source,
                target_branch: base,
                title,
                description,
                remove_source_branch: false,
            },
            existing,
        });
    }
    Ok(plans)
}

fn preview(plans: &[MergeRequestPlan]) -> String {
    let mut preview = String::new();
    for plan in plans {
        let action = plan.existing.as_ref().map_or_else(
            || "Create MR".to_owned(),
            |mr| format!("Update !{}", mr.iid),
        );
        let create = &plan.create;
        let _ = writeln!(
            preview,
            "{action}: {} ({} -> {})",
            create.title, create.source_branch, create.target_branch
        );
    }
    preview
}

fn publish_merge_requests(
    plans: Vec<MergeRequestPlan>,
    project: &str,
    repository_root: &Path,
    mut metadata: StackMetadata,
    services: &dyn CommandServices,
) -> Result<CommandResult, CommandError> {
    let mut stdout = String::new();
    for plan in plans {
        check_interrupted()?;
        let (action, mr) =
            match services.publish_gitlab_merge_request(project, &plan.create, plan.existing) {
                Ok(result) => result,
                Err(error) => {
                    let _ = writeln!(
                        stdout,
                        "Branches were pushed, but publishing `{}` failed: {error}",
                        plan.create.source_branch
                    );
                    return Ok(CommandResult::with_exit_code(stdout, 1));
                }
            };
        let url = format!("https://{API_HOST}/{project}/-/merge_requests/{}", mr.iid);
        let action = match action {
            GitLabPublishAction::Created => "Created",
            GitLabPublishAction::Updated => "Updated",
            GitLabPublishAction::Unchanged => "Already up to date:",
        };
        let link = osc8_link(&url, &format!("!{}", mr.iid));
        let _ = writeln!(stdout, "{action} {link} {}", mr.title);
        let record = PullRequestRecord {
            number: mr.iid,
            title: mr.title,
            body: mr.description,
            head_branch: mr.source_branch,
            base_branch: mr.target_branch,
            html_url: Some(url),
            draft: mr.draft,
            merged: false,
            reviewers: ReviewerSelection::default(),
        };
        let updated_metadata = domain::upsert_stack_metadata_pull_requests(&[record], &metadata);
        if updated_metadata != metadata {
            if let Err(error) = write_stack_metadata(repository_root, &updated_metadata) {
                let _ = writeln!(stdout, "Could not save local stack metadata: {error}");
                return Ok(CommandResult::with_exit_code(stdout, 1));
            }
            metadata = updated_metadata;
        }
    }
    Ok(CommandResult::success(stdout))
}

fn publish_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::GitLabPublish {
        message: error.to_string(),
    }
}
