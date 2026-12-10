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

/// Runs stack publish with GitLab's project and reviewer policy.
pub(super) fn publish(
    publisher: StackPublisher<'_>,
    request: &StackPublishRequest,
    context: &LocalRepositoryContext,
    origin: &HostedRepository,
) -> Result<CommandResult, CommandError> {
    if !origin.supports_gitlab_api() {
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
    let repository_url = publisher.repository.https_url();
    publisher.run(
        GitLabPublish {
            context,
            repository: &publisher.repository,
            repository_url: &repository_url,
            target: &publisher.target,
            services: publisher.services,
            reviewers: ReviewerAccounts::default(),
        },
        request,
    )
}

struct GitLabPublish<'a> {
    context: &'a LocalRepositoryContext,
    repository: &'a RequestRepository,
    repository_url: &'a str,
    target: &'a GitSyncTarget<'a>,
    services: &'a dyn CommandServices,
    reviewers: ReviewerAccounts,
}

impl<'a> PublishAdapter for GitLabPublish<'a> {
    type Plan = MergeRequestPlan<'a>;
    type Report = PublishedMergeRequest;

    fn prepare(
        &self,
        selection: StackPublishSelection,
        _task_id: Option<&str>,
        request: &StackPublishRequest,
    ) -> Result<(StackPublishFacts, Vec<PullRequestEventEffect>), CommandError> {
        let facts = non_empty_stack_publish_facts(
            self.services.stack_publish_facts(self.target, &selection)?,
        )?;
        let intent_indexes = stack_publish_intent_indexes(&facts, request.apply_to_stack);
        validate_stack_publish_intent(&facts, request, &intent_indexes)?;
        Ok((facts, Vec::new()))
    }

    fn plan(
        &self,
        inputs: PublishPlanInputs<'_>,
        _span: &mut PerfSpan,
    ) -> Result<Vec<Self::Plan>, CommandError> {
        run_repo_checks_for_slug(
            self.context.workspace_root.as_path(),
            &self.context.config,
            &self.repository.slug,
            self.services,
            RepoCheckTrigger::PullRequest,
            &stack_publish_changed_files(inputs.facts, &inputs.facts.publish_indexes),
        )?;
        plan_merge_requests(
            inputs.facts,
            inputs.task_ids,
            inputs.readiness,
            &self.repository.slug,
            self.repository_url,
            &self.context.config.repo,
            self.services,
        )
    }

    fn reviewer_names(
        &mut self,
        plans: &[Self::Plan],
        logins: &[String],
        progress: &dyn ProgressSink,
        span: &mut PerfSpan,
    ) -> Result<BTreeMap<String, String>, CommandError> {
        self.reviewers = ReviewerAccounts::from_plans(plans);
        self.reviewers
            .load_missing(&self.repository.slug, logins, self.services, progress, span);
        Ok(self.reviewers.display_names(logins))
    }

    fn prepare_reviewers(&self, plans: &mut [Self::Plan]) -> Result<(), CommandError> {
        for plan in plans {
            plan.reviewer_ids = self
                .reviewers
                .selected_ids(&self.repository.slug, &plan.details.reviewers)?;
        }
        Ok(())
    }

    fn write_request(
        &self,
        plan: Self::Plan,
        _branch: publish_git::PublishedBranch,
        _metadata_only: bool,
        _event_handlers: bool,
    ) -> Result<Self::Report, CommandError> {
        let create = GitLabMergeRequestCreate {
            source_branch: plan.details.bookmark.branch,
            target_branch: plan.details.base,
            title: plan.api_title,
            description: plan.details.body,
            remove_source_branch: false,
            reviewer_ids: plan.reviewer_ids,
        };
        let (action, mr) = self
            .services
            .publish_gitlab_merge_request(&self.repository.slug, &create, plan.existing)
            .map_err(publish_error)?;
        Ok(PublishedMergeRequest {
            action: match action {
                GitLabPublishAction::Created => PullRequestAction::Created,
                GitLabPublishAction::Updated | GitLabPublishAction::Unchanged => {
                    PullRequestAction::Updated
                }
            },
            record: mr.pull_request_record(self.repository_url),
            base: plan.details.base_pull_request,
        })
    }

    fn finish(
        &self,
        completed: CompletedPublish<'_, Self::Report>,
        span: &mut PerfSpan,
    ) -> Result<PullRequestStackPublishUpdate, CommandError> {
        let branches = completed
            .reports
            .iter()
            .map(|report| report.record.head_branch.clone())
            .collect::<Vec<_>>();
        let published = completed
            .reports
            .iter()
            .map(|report| (report.record.number, report.record.clone()))
            .collect::<BTreeMap<_, _>>();
        span.measure(
            "update_stack",
            [perf_attr("report_count", completed.reports.len())],
            || {
                stack_descriptions::refresh_published_stack_descriptions(
                    self.repository,
                    completed.metadata,
                    &branches,
                    &published,
                    self.services,
                )
            },
        )
    }
}

struct PublishedMergeRequest {
    action: PullRequestAction,
    record: PullRequestRecord,
    base: Option<PullRequestRecord>,
}

impl PublishReport for PublishedMergeRequest {
    fn pull_request(&self) -> &PullRequestRecord {
        &self.record
    }

    fn base_pull_request(&self) -> Option<&PullRequestRecord> {
        self.base.as_ref()
    }

    fn action(&self) -> PullRequestAction {
        self.action
    }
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

    fn details_mut(&mut self) -> &mut PullRequestPlanDetails {
        &mut self.details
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
    let mut validated_bases = BTreeSet::new();
    let mut requests_by_branch: BTreeMap<String, Option<PullRequestRecord>> = BTreeMap::new();
    plan_in_stack_order(facts, |index, stack_base, planned_branches| {
        let workspace = &facts.nodes[index].workspace;
        let bookmark = domain::plan_gitlab_bookmark(
            &username,
            task_ids.get(&index).map(String::as_str),
            workspace,
        )?;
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
            .get(&index)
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
        requests_by_branch.insert(source.clone(), existing_pull_request.clone());
        Ok(MergeRequestPlan {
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
        })
    })
}

fn publish_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::GitLabPublish {
        message: error.to_string(),
    }
}
