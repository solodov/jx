use super::*;

/// Borrows the reviewer state that selection needs from either provider's plan.
pub(super) struct PublishReviewerPlan<'a> {
    pub(super) draft: bool,
    pub(super) existing: Option<&'a ReviewerSelection>,
    pub(super) candidates: &'a [ReviewerCandidate],
    pub(super) selected: &'a mut ReviewerSelection,
}

impl<'a> From<&'a mut PullRequestPlan> for PublishReviewerPlan<'a> {
    fn from(plan: &'a mut PullRequestPlan) -> Self {
        Self {
            draft: plan.draft,
            existing: plan.existing_pull_request.as_ref().map(|pr| &pr.reviewers),
            candidates: &plan.reviewer_candidates,
            selected: &mut plan.reviewers,
        }
    }
}

/// Applies shared selection only to ready PRs, allowing explicit additions to one targeted draft.
pub(super) fn select_publish_reviewers(
    plans: &mut [PublishReviewerPlan<'_>],
    intent_positions: &BTreeSet<usize>,
    request: &StackPublishRequest,
    selector: &dyn ReviewerSelector,
    display_names: &BTreeMap<String, String>,
    span: &mut PerfSpan,
) -> Result<(), ReviewerSelectionError> {
    let ready_positions = intent_positions
        .iter()
        .copied()
        .filter(|position| !plans[*position].draft)
        .collect::<BTreeSet<_>>();
    let explicit_draft = targets_one_draft(plans, intent_positions, request);

    if let Some(notice) = draft_reviewer_scope_notice(
        plans.iter().any(|plan| plan.draft),
        !ready_positions.is_empty(),
        !request.reviewers.is_empty(),
        explicit_draft,
    ) {
        if io::stderr().is_terminal() {
            eprintln!("{notice}");
        }
    }

    let candidates = reviewer_candidates(plans, &ready_positions);
    let preselected = preselected_reviewers(plans, &ready_positions, &request.reviewers);
    let selected = span.measure(
        "reviewer_selection",
        [
            perf_attr("candidate_count", candidates.len()),
            perf_attr("reviewer_arg_count", request.reviewers.len()),
            perf_attr("preselected_reviewer_count", preselected.len()),
            perf_attr("ready_pr_count", ready_positions.len()),
            perf_attr("explicit_draft", explicit_draft),
        ],
        || {
            if ready_positions.is_empty() {
                Ok(ReviewerSelection::default())
            } else {
                selector.select_reviewers(&candidates, &preselected, display_names)
            }
        },
    )?;

    for (position, plan) in plans.iter_mut().enumerate() {
        *plan.selected = if ready_positions.contains(&position) {
            selected.clone()
        } else if explicit_draft {
            let explicit = selection_from_targets(&request.reviewers);
            let existing = plan.existing.cloned().unwrap_or_default();
            ReviewerSelection::new(
                existing.users.into_iter().chain(explicit.users),
                existing.teams.into_iter().chain(explicit.teams),
            )
        } else {
            ReviewerSelection::default()
        };
    }
    Ok(())
}

/// Collects user identities needed by the reviewer picker and per-PR previews.
pub(super) fn publish_reviewer_logins(
    plans: &[PublishReviewerPlan<'_>],
    positions: &BTreeSet<usize>,
    request: &StackPublishRequest,
) -> Vec<String> {
    let mut logins = BTreeSet::new();
    let mut targets = Vec::new();
    let mut has_ready = false;
    for &position in positions {
        let plan = &plans[position];
        if !plan.selected.is_empty() {
            logins.extend(plan.selected.users.iter().cloned());
        }
        if let Some(existing) = plan.existing {
            logins.extend(existing.users.iter().cloned());
        }
        if !plan.draft {
            has_ready = true;
            targets.extend(plan.candidates.iter().map(|candidate| &candidate.target));
        }
    }
    if has_ready || targets_one_draft(plans, positions, request) {
        targets.extend(&request.reviewers);
    }
    for target in targets {
        if let ReviewerTarget::User { login } = target {
            logins.insert(login.clone());
        }
    }
    logins.into_iter().collect()
}

fn targets_one_draft(
    plans: &[PublishReviewerPlan<'_>],
    intent_positions: &BTreeSet<usize>,
    request: &StackPublishRequest,
) -> bool {
    !request.apply_to_stack
        && !request.revisions.is_empty()
        && !request.reviewers.is_empty()
        && plans.len() == 1
        && plans[0].draft
        && intent_positions.contains(&0)
}

fn draft_reviewer_scope_notice(
    has_drafts: bool,
    has_ready_prs: bool,
    has_cli_reviewers: bool,
    explicit_draft: bool,
) -> Option<&'static str> {
    if explicit_draft || !has_drafts {
        return None;
    }
    if has_ready_prs {
        return Some("Reviewers apply to ready PRs only; draft PRs keep existing reviewers.");
    }
    if has_cli_reviewers {
        return Some(
            "Reviewer flags were not applied because every selected PR is a draft. Use --ready to publish ready PRs, or target one draft with -r REVISION -R REVIEWER.",
        );
    }
    None
}

fn reviewer_candidates(
    plans: &[PublishReviewerPlan<'_>],
    positions: &BTreeSet<usize>,
) -> Vec<ReviewerCandidate> {
    let mut candidates: Vec<ReviewerCandidate> = Vec::new();
    for candidate in plans
        .iter()
        .enumerate()
        .filter(|(position, _)| positions.contains(position))
        .flat_map(|(_, plan)| plan.candidates.iter().cloned())
    {
        if let Some(existing) = candidates
            .iter_mut()
            .find(|existing| existing.target.matches_identity(&candidate.target))
        {
            for reason in candidate.reasons {
                if !existing.reasons.contains(&reason) {
                    existing.reasons.push(reason);
                }
            }
        } else {
            candidates.push(candidate);
        }
    }
    candidates
}

fn preselected_reviewers(
    plans: &[PublishReviewerPlan<'_>],
    positions: &BTreeSet<usize>,
    cli_reviewers: &[ReviewerTarget],
) -> Vec<ReviewerTarget> {
    let mut reviewers = Vec::new();
    for reviewer in cli_reviewers {
        push_reviewer_target(&mut reviewers, reviewer.clone());
    }
    for plan in plans
        .iter()
        .enumerate()
        .filter(|(position, _)| positions.contains(position))
        .map(|(_, plan)| plan)
    {
        if let Some(existing) = plan.existing {
            for user in &existing.users {
                push_reviewer_target(&mut reviewers, ReviewerTarget::user(user.clone()));
            }
            for team in &existing.teams {
                push_reviewer_target(
                    &mut reviewers,
                    ReviewerTarget::team(team.clone(), team.clone()),
                );
            }
        }
        for candidate in plan.candidates {
            if reviewer_candidate_keeps_existing_review_selection(candidate) {
                push_reviewer_target(&mut reviewers, candidate.target.clone());
            }
        }
    }
    reviewers
}

/// Returns whether prior PR activity should keep a reviewer checked after GitHub clears a request.
fn reviewer_candidate_keeps_existing_review_selection(candidate: &ReviewerCandidate) -> bool {
    candidate.reasons.iter().any(|reason| {
        matches!(
            reason.as_str(),
            "already requested" | "already approved" | "commented" | "comments addressed"
        )
    })
}

fn push_reviewer_target(reviewers: &mut Vec<ReviewerTarget>, reviewer: ReviewerTarget) {
    if !reviewers
        .iter()
        .any(|existing| existing.matches_identity(&reviewer))
    {
        reviewers.push(reviewer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_draft_notice_is_quiet_without_cli_reviewers() {
        assert_eq!(draft_reviewer_scope_notice(true, false, false, false), None);
    }

    #[test]
    fn all_draft_notice_explains_ignored_cli_reviewers() {
        assert_eq!(
            draft_reviewer_scope_notice(true, false, true, false),
            Some(
                "Reviewer flags were not applied because every selected PR is a draft. Use --ready to publish ready PRs, or target one draft with -r REVISION -R REVIEWER.",
            )
        );
    }

    #[test]
    fn mixed_draft_notice_explains_ready_only_scope() {
        assert_eq!(
            draft_reviewer_scope_notice(true, true, false, false),
            Some("Reviewers apply to ready PRs only; draft PRs keep existing reviewers.")
        );
    }

    #[test]
    fn explicit_draft_reviewer_opt_in_stays_quiet() {
        assert_eq!(draft_reviewer_scope_notice(true, false, true, true), None);
    }
}
