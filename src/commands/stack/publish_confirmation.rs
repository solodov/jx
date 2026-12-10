use super::*;

/// Provides the same preview and confirmation inputs for either publish backend.
pub(super) trait StackPublishPlan {
    fn details(&self) -> &PullRequestPlanDetails;
    fn details_mut(&mut self) -> &mut PullRequestPlanDetails;
    fn preview(&self) -> PullRequestPreview<'_>;
}

impl StackPublishPlan for PullRequestPlan {
    fn details(&self) -> &PullRequestPlanDetails {
        &self.details
    }

    fn details_mut(&mut self) -> &mut PullRequestPlanDetails {
        &mut self.details
    }

    fn preview(&self) -> PullRequestPreview<'_> {
        self.into()
    }
}

pub(super) struct StackPublishPlanSelection<P> {
    pub(super) plans: Vec<P>,
    pub(super) context_only_pull_requests: Vec<PullRequestRecord>,
    pub(super) skipped_count: usize,
    pub(super) has_approval: bool,
}

/// Confirms each selected request in stack order, skipping descendants of a declined new request.
pub(super) fn confirm_stack_publish_plans<P: StackPublishPlan>(
    plans: Vec<P>,
    intent_plan_positions: &BTreeSet<usize>,
    prompts: &PromptHandlers<'_>,
    current_dir: &Path,
    prepare_effects: &[PullRequestEventEffect],
    display_names: &BTreeMap<String, String>,
) -> Result<StackPublishPlanSelection<P>, CommandError> {
    let mut selected = StackPublishPlanSelection {
        plans: Vec::new(),
        context_only_pull_requests: Vec::new(),
        skipped_count: 0,
        has_approval: false,
    };
    let mut blocked_branches = BTreeSet::new();
    for (position, plan) in plans.into_iter().enumerate() {
        let details = plan.details();
        if blocked_branches.contains(&details.base) {
            blocked_branches.insert(details.bookmark.branch.clone());
            selected.skipped_count += 1;
            continue;
        }

        if !intent_plan_positions.contains(&position) {
            if details.existing_pull_request.is_some() {
                selected.plans.push(plan);
            } else {
                blocked_branches.insert(details.bookmark.branch.clone());
                selected.skipped_count += 1;
            }
            continue;
        }

        let preview = plan.preview();
        prompts.pull_request_previewer.show_preview(
            &preview,
            current_dir,
            prepare_effects,
            display_names,
        )?;
        if prompts
            .pull_request_confirmer
            .confirm_pull_request(&preview)?
        {
            selected.has_approval = true;
            selected.plans.push(plan);
        } else {
            if let Some(existing) = preview.existing_pull_request {
                selected.context_only_pull_requests.push(existing.clone());
            } else {
                blocked_branches.insert(preview.head.to_owned());
            }
            selected.skipped_count += 1;
        }
    }
    Ok(selected)
}
