use std::fmt::Write as _;

use super::*;
use crate::{
    gitlab::{
        merge_request_title, GitLabError, GitLabMergeRequest, GitLabMergeRequestCreate,
        GitLabPublishAction, GitLabReviewer,
    },
    repository::RepoConfig,
};

mod reviewer_accounts;
mod stack_descriptions;

use reviewer_accounts::ReviewerAccounts;

/// Publishes the selected GitLab changes with the same jj selection and bookmark rules as GitHub.
pub(super) fn publish(
    request: &StackPublishRequest,
    context: &LocalRepositoryContext,
    repository: &HostedRepository,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    prompts: &PromptHandlers<'_>,
    environment: &RuntimeEnvironment,
) -> Result<CommandResult, CommandError> {
    if !repository.supports_gitlab_api() {
        return Err(publish_error(
            "GitLab pull request publishing currently supports GitLab.com only.",
        ));
    }
    if !request.labels.is_empty() || !request.fixes.is_empty() || request.fixes_attached {
        return Err(stack_publish_intent_usage_error(
            "GitLab publish does not yet support label or fixes options",
        ));
    }
    if let Some(ReviewerTarget::Team { name, .. }) = request
        .reviewers
        .iter()
        .find(|reviewer| matches!(reviewer, ReviewerTarget::Team { .. }))
    {
        return Err(stack_publish_intent_usage_error(format!(
            "GitLab cannot request a review from `{name}`; select individual usernames instead."
        )));
    }
    let project = repository.slug();
    let repository_url = repository.https_url();
    let workspace_root = &context.workspace_root;
    let target = GitSyncTarget {
        workspace_root,
        slug: project.clone(),
        rebase_strategy: RepoSyncRebaseStrategy::Always,
    };
    let request_repository = RequestRepository::from(repository);
    let metadata = read_origin_stack_metadata(
        &context.repository_root,
        &request_repository,
        StackMetadataTrust::ExtendVerified,
    )?;
    progress.status("Loading publish stack…");
    let revisions = resolve_stack_publish_revisions(
        &context.repository_root,
        workspace_root,
        &request_repository,
        services,
        &request.revisions,
    )?;
    let selection = stack_publish_selection(&revisions, request.apply_to_stack);
    let facts = non_empty_stack_publish_facts(services.stack_publish_facts(&target, &selection)?)?;
    let intent_indexes = stack_publish_intent_indexes(&facts, request.apply_to_stack);
    validate_stack_publish_intent(&facts, request, &intent_indexes)?;
    let readiness = stack_readiness_by_index(&facts, request, &intent_indexes, |revisions| {
        let selection = StackPublishSelection::ExplicitRevisions {
            revisions: resolve_stack_publish_revisions(
                &context.repository_root,
                workspace_root,
                &request_repository,
                services,
                &[revisions.to_owned()],
            )?,
        };
        Ok(services.stack_publish_facts(&target, &selection)?)
    })?;
    let task_id = match (&request.task_id, request.no_task_id) {
        (Some(task_id), _) => Some(task_id.clone()),
        (None, true) => None,
        (None, false) => read_workspace_metadata(workspace_root)?.task_id,
    };
    let task_ids = stack_publish_task_ids_by_index(&intent_indexes, task_id.as_deref());
    run_repo_checks_for_slug(
        workspace_root,
        &context.config,
        &project,
        services,
        RepoCheckTrigger::PullRequest,
        &stack_publish_changed_files(&facts, &facts.publish_indexes),
    )?;

    progress.status("Planning pull requests…");
    let mut plans = plan_merge_requests(
        &facts,
        &task_ids,
        &readiness,
        &project,
        &repository_url,
        &context.config.repo,
        services,
    )?;
    let mut accounts = ReviewerAccounts::from_plans(&plans);
    let mut reviewer_plans = plans
        .iter_mut()
        .map(|plan| reviewers::PublishReviewerPlan::from(&mut plan.details))
        .collect::<Vec<_>>();
    let intent_positions = stack_publish_intent_plan_positions(&facts, &intent_indexes);
    let logins = reviewers::publish_reviewer_logins(&reviewer_plans, &intent_positions, request);
    let mut span = PerfLog::from_environment(environment).start(
        "gitlab.stack_publish.reviewers",
        [perf_attr("repo", project.as_str())],
    );
    accounts.load_missing(&project, &logins, services, progress, &mut span);
    let display_names = accounts.display_names(&logins);
    progress.finish();
    check_interrupted()?;
    let selection = reviewers::select_publish_reviewers(
        &mut reviewer_plans,
        &intent_positions,
        request,
        prompts.reviewer_selector,
        &display_names,
        &mut span,
    );
    span.end();
    match selection {
        Ok(()) => {}
        Err(ReviewerSelectionError::Cancelled) => {
            return Ok(CommandResult::success("cancelled\n".to_owned()));
        }
        Err(error) => return Err(error.into()),
    }
    for plan in &mut plans {
        plan.reviewer_ids = accounts.selected_ids(&project, &plan.details.reviewers)?;
    }

    let confirmation_indexes = stack_publish_confirmation_indexes(&intent_indexes, &readiness);
    let confirmation_positions = stack_publish_intent_plan_positions(&facts, &confirmation_indexes);
    let selected = confirm_stack_publish_plans(
        plans,
        &confirmation_positions,
        prompts,
        environment.current_dir(),
        &[],
        &display_names,
    )?;
    let plans = selected.plans;
    if plans.is_empty() {
        return Ok(CommandResult::success("cancelled\n".to_owned()));
    }

    let targets = plans
        .iter()
        .map(|plan| {
            (
                plan.details.bookmark.branch.clone(),
                plan.details.target_commit_id.clone(),
            )
        })
        .collect::<Vec<_>>();
    let mut git_span = PerfLog::from_environment(environment).start(
        "gitlab.stack_publish.git",
        [perf_attr("repo", project.as_str())],
    );
    let branches = publish_git::push_confirmed_bookmarks(
        workspace_root,
        &targets,
        services,
        progress,
        &mut git_span,
    );
    if let Err(error) = &branches {
        git_span.record_error(error);
    }
    git_span.end();
    let metadata_only =
        publish_git::metadata_only(&branches?, plans.iter().all(|plan| plan.existing.is_some()));
    progress.status(if metadata_only {
        "Updating pull request metadata…"
    } else {
        "Publishing pull requests…"
    });
    let result = publish_merge_requests(
        plans,
        &request_repository,
        &context.repository_root,
        metadata,
        selected.context_only_pull_requests,
        services,
    );
    progress.finish();
    result
}

struct MergeRequestPlan<'a> {
    repository_url: &'a str,
    details: PullRequestPlanDetails,
    api_title: String,
    reviewer_ids: Option<Vec<u64>>,
    existing: Option<GitLabMergeRequest>,
}

impl StackPublishPlan for MergeRequestPlan<'_> {
    fn details(&self) -> &PullRequestPlanDetails {
        &self.details
    }

    fn preview(&self) -> PullRequestPreview<'_> {
        PullRequestPreview::from_details(
            &self.details,
            self.repository_url,
            gitlab_branch_url(self.repository_url, &self.details.bookmark.branch),
            gitlab_branch_url(self.repository_url, &self.details.base),
        )
    }
}

/// Plans the shared preview separately from the title GitLab uses to encode readiness.
fn plan_merge_requests<'a>(
    facts: &StackPublishFacts,
    task_ids: &BTreeMap<usize, String>,
    readiness: &BTreeMap<usize, PullRequestReadiness>,
    project: &str,
    repository_url: &'a str,
    config: &RepoConfig,
    services: &dyn CommandServices,
) -> Result<Vec<MergeRequestPlan<'a>>, CommandError> {
    let username = services.gitlab_username().map_err(publish_error)?;
    let mut plans = Vec::new();
    let mut planned_branches = BTreeMap::new();
    let mut validated_bases = BTreeSet::new();
    let mut requests_by_branch: BTreeMap<String, Option<PullRequestRecord>> = BTreeMap::new();
    for index in &facts.publish_indexes {
        check_interrupted()?;
        let workspace = &facts.nodes[*index].workspace;
        let bookmark = domain::plan_gitlab_bookmark(
            &username,
            task_ids.get(index).map(String::as_str),
            workspace,
        )?;
        let stack_base = stack_publish_base(facts, *index, &planned_branches);
        let base = stack_base
            .clone()
            .unwrap_or_else(|| workspace.trunk.branch.clone());
        let source = &bookmark.branch;
        if source == &base || planned_branches.values().any(|branch| branch == source) {
            return Err(publish_error(format!(
                "Conflicting pull request branch `{source}`."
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
            .gitlab_open_merge_request(project, source)
            .map_err(publish_error)?;
        let existing_pull_request = existing
            .as_ref()
            .map(|mr| mr.pull_request_record(repository_url));
        let description = match existing.as_ref().and_then(|mr| mr.description.as_deref()) {
            Some(existing_body) => {
                domain::pull_request_body_preserving_stack_context(&description, existing_body)
            }
            None => description,
        };
        let draft = readiness
            .get(index)
            .copied()
            .unwrap_or_default()
            .desired_draft(existing_pull_request.as_ref());
        let api_title = merge_request_title(&title, draft);
        if api_title.is_empty() {
            return Err(publish_error(format!(
                "Pull request title for `{source}` is empty after removing draft markers."
            )));
        }

        let base_pull_request = if let Some(branch) = stack_base {
            if let Some(pr) = requests_by_branch.get(&branch) {
                pr.clone()
            } else {
                let pr = services
                    .gitlab_open_merge_request(project, &branch)
                    .map_err(publish_error)?
                    .as_ref()
                    .map(|mr| mr.pull_request_record(repository_url));
                requests_by_branch.insert(branch, pr.clone());
                pr
            }
        } else {
            None
        };
        let preview_title = merge_request_title(&title, false);
        planned_branches.insert(*index, source.clone());
        requests_by_branch.insert(source.clone(), existing_pull_request.clone());
        plans.push(MergeRequestPlan {
            repository_url,
            details: PullRequestPlanDetails {
                bookmark,
                target_commit_id: workspace.target_change.commit_id.clone(),
                title: if preview_title.is_empty() {
                    title
                } else {
                    preview_title
                },
                body: description,
                changed_files: workspace.changed_files.clone(),
                change_lines: workspace.change_lines.clone(),
                base,
                base_pull_request,
                labels: Vec::new(),
                draft,
                existing_pull_request,
                reviewer_candidates: config
                    .reviewer_candidates_for_slug(project, &workspace.changed_files)
                    .into_iter()
                    .filter(|candidate| matches!(candidate.target, ReviewerTarget::User { .. }))
                    .collect(),
                reviewers: ReviewerSelection::default(),
            },
            api_title,
            reviewer_ids: None,
            existing,
        });
    }
    Ok(plans)
}

fn publish_merge_requests(
    plans: Vec<MergeRequestPlan<'_>>,
    repository: &RequestRepository,
    repository_root: &Path,
    mut metadata: StackMetadata,
    mut pending_records: Vec<PullRequestRecord>,
    services: &dyn CommandServices,
) -> Result<CommandResult, CommandError> {
    let mut stdout = String::new();
    let mut published = BTreeMap::new();
    let mut published_branches = Vec::new();
    for plan in plans {
        check_interrupted()?;
        let create = GitLabMergeRequestCreate {
            source_branch: plan.details.bookmark.branch,
            target_branch: plan.details.base,
            title: plan.api_title,
            description: plan.details.body,
            remove_source_branch: false,
            reviewer_ids: plan.reviewer_ids,
        };
        let (action, mr) =
            match services.publish_gitlab_merge_request(&repository.slug, &create, plan.existing) {
                Ok(result) => result,
                Err(error) => {
                    let _ = writeln!(
                        stdout,
                        "Branches were pushed, but publishing `{}` failed: {error}",
                        create.source_branch
                    );
                    return Ok(CommandResult::with_exit_code(stdout, 1));
                }
            };
        let action = match action {
            GitLabPublishAction::Created => PullRequestAction::Created,
            GitLabPublishAction::Updated | GitLabPublishAction::Unchanged => {
                PullRequestAction::Updated
            }
        };
        let record = mr.pull_request_record(plan.repository_url);
        stdout.push_str(&render_pull_request(plan.repository_url, action, &record));
        if let Some(base) = plan.details.base_pull_request {
            if !published.contains_key(&base.number)
                && !pending_records
                    .iter()
                    .any(|record| record.number == base.number)
            {
                pending_records.push(base);
            }
        }
        published_branches.push(record.head_branch.clone());
        published.insert(record.number, record.clone());
        pending_records.push(record);
        let updated_metadata =
            domain::upsert_stack_metadata_pull_requests(&pending_records, &metadata);
        pending_records.clear();
        if updated_metadata != metadata {
            if let Err(error) =
                write_origin_stack_metadata(repository_root, repository, &updated_metadata)
            {
                let _ = writeln!(stdout, "Could not save local stack metadata: {error}");
                return Ok(CommandResult::with_exit_code(stdout, 1));
            }
            metadata = updated_metadata;
        }
    }
    let refreshed = stack_descriptions::refresh_published_stack_descriptions(
        repository,
        &metadata,
        &published_branches,
        &published,
        services,
    );
    check_interrupted()?;
    match refreshed {
        Ok(update) => {
            append_stack_update(&mut stdout, &repository.https_url(), &update, false);
            Ok(CommandResult::success(stdout))
        }
        Err(error) => {
            let _ = writeln!(
                stdout,
                "Pull requests were published, but refreshing stack descriptions failed: {error}"
            );
            Ok(CommandResult::with_exit_code(stdout, 1))
        }
    }
}

fn publish_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::GitLabPublish {
        message: error.to_string(),
    }
}
