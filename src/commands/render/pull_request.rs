use super::*;

/// Renders the result of publishing one pull request.
pub(in crate::commands) fn render_pull_request(
    repository_url: &str,
    action: PullRequestAction,
    request: &PullRequestRecord,
) -> String {
    format!(
        "{} {}\n",
        pull_request_action(action),
        linked_pull_request_text(repository_url, request)
    )
}

/// The facts the preview and confirmation need, independent of how the request is published.
pub(in crate::commands) struct PullRequestPreview<'a> {
    pub repository_url: &'a str,
    pub head: &'a str,
    pub head_url: String,
    pub base: &'a str,
    pub base_url: String,
    pub base_pull_request: Option<&'a PullRequestRecord>,
    pub title: &'a str,
    pub body: &'a str,
    pub change_lines: &'a [String],
    pub existing_pull_request: Option<&'a PullRequestRecord>,
    pub draft: bool,
    pub reviewers: Option<&'a ReviewerSelection>,
    pub reviewers_changed: bool,
    pub labels: &'a [String],
}

impl<'a> From<&'a PullRequestPlan> for PullRequestPreview<'a> {
    fn from(plan: &'a PullRequestPlan) -> Self {
        let repository_url = &plan.repository.github_url;
        Self::from_details(
            &plan.details,
            repository_url,
            bookmark_pull_request_url(repository_url, &plan.details.bookmark.branch),
            branch_url(repository_url, &plan.details.base),
        )
    }
}

impl<'a> PullRequestPreview<'a> {
    /// Projects the shared plan with links supplied by the provider.
    pub(in crate::commands) fn from_details(
        plan: &'a PullRequestPlanDetails,
        repository_url: &'a str,
        head_url: String,
        base_url: String,
    ) -> Self {
        Self {
            repository_url,
            head: &plan.bookmark.branch,
            head_url,
            base: &plan.base,
            base_url,
            base_pull_request: plan.base_pull_request.as_ref(),
            title: &plan.title,
            body: &plan.body,
            change_lines: &plan.change_lines,
            existing_pull_request: plan.existing_pull_request.as_ref(),
            draft: plan.draft,
            reviewers: Some(plan.effective_reviewers()),
            reviewers_changed: !plan.reviewers.is_empty(),
            labels: &plan.labels,
        }
    }
}

/// Wraps shared commit content from the publish plan in PR headers and workflow metadata.
pub(in crate::commands) fn render_pull_request_preview(
    plan: &PullRequestPreview<'_>,
    current_dir: &Path,
    prepare_effects: &[PullRequestEventEffect],
    display_names: &BTreeMap<String, String>,
    output: OutputMode,
) -> Result<String, JjError> {
    let mut header = vec![pull_request_preview_header(plan)];
    header.extend(
        prepare_effects
            .iter()
            .filter_map(pull_request_prepare_event_summary),
    );
    let header = header
        .into_iter()
        .map(|line| style_log_line(&line, output.color))
        .collect::<Vec<_>>()
        .join("\n");

    let mut description = plan.title.to_owned();
    if !plan.body.is_empty() {
        description.push_str("\n\n");
        description.push_str(plan.body);
    }
    let mut blocks = vec![header];
    let content = render_commit_content(&description, plan.change_lines, current_dir, output)?;
    if !content.is_empty() {
        blocks.push(content);
    }

    let mut metadata = vec![pull_request_reviewer_preview(plan, display_names)];
    if !plan.labels.is_empty() {
        metadata.push(format!("Labels: {}", plan.labels.join(", ")));
    }
    blocks.push(metadata.join("\n"));

    Ok(format!("{}\n", blocks.join("\n\n")))
}

/// Shows the effective reviewers and distinguishes preserved requests from explicit draft additions.
fn pull_request_reviewer_preview(
    plan: &PullRequestPreview<'_>,
    display_names: &BTreeMap<String, String>,
) -> String {
    let mut names = Vec::new();
    if let Some(reviewers) = plan.reviewers {
        names.extend(
            reviewers
                .users
                .iter()
                .map(|login| pull_request_user_full_name(login, display_names).to_owned()),
        );
        names.extend(reviewers.teams.iter().map(|team| format!("{team} (team)")));
    }
    let note = if !plan.reviewers_changed && !names.is_empty() {
        " (unchanged)"
    } else if plan.draft && plan.reviewers_changed {
        " (explicit draft request)"
    } else if plan.draft {
        " (draft)"
    } else {
        ""
    };
    let summary = if names.is_empty() {
        "none".to_owned()
    } else {
        names.join(", ")
    };
    format!("Reviewers: {summary}{note}")
}

/// Uses a user's full public name for publishing UI, falling back to their GitHub login.
pub(in crate::commands) fn pull_request_user_full_name<'a>(
    login: &'a str,
    display_names: &'a BTreeMap<String, String>,
) -> &'a str {
    display_names
        .get(login)
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(login)
}

const LOG_LINE_STYLE: &str = "\x1b[2m\x1b[38;5;244m";
const RESET_STYLE: &str = "\x1b[0m";

pub(in crate::commands) fn style_log_line(line: &str, color: bool) -> String {
    if color {
        format!("{LOG_LINE_STYLE}{line}{RESET_STYLE}")
    } else {
        line.to_owned()
    }
}

fn pull_request_preview_header(plan: &PullRequestPreview<'_>) -> String {
    let head = osc8_link(&plan.head_url, plan.head);
    let base = plan.base_pull_request.map_or_else(
        || osc8_link(&plan.base_url, plan.base),
        |pull_request| linked_pull_request_text(plan.repository_url, pull_request),
    );
    match plan.existing_pull_request {
        Some(existing) => {
            let verb = match (existing.draft, plan.draft) {
                (true, false) => "Updating and marking ready",
                (false, true) => "Updating and marking draft",
                (_, true) => "Updating draft",
                _ => "Updating",
            };
            format!(
                "{verb} {}: {head} → {base}",
                linked_pull_request_text(plan.repository_url, existing)
            )
        }
        None => {
            let verb = if plan.draft {
                "Creating draft"
            } else {
                "Creating"
            };
            format!("{verb}: {head} → {base}")
        }
    }
}

fn pull_request_prepare_event_summary(effect: &PullRequestEventEffect) -> Option<String> {
    match &effect.kind {
        PullRequestEventEffectKind::UpdatedTitle { .. } => Some(format!(
            "Event[{}]: Added task ID to the title",
            pull_request_event_display_name(effect)
        )),
        PullRequestEventEffectKind::AddLabels { .. }
        | PullRequestEventEffectKind::LabelsAlreadyPresent { .. }
        | PullRequestEventEffectKind::OpenPullRequest { .. }
        | PullRequestEventEffectKind::TitleAlready { .. } => None,
    }
}

pub(in crate::commands) fn pull_request_event_display_name(
    effect: &PullRequestEventEffect,
) -> &str {
    effect
        .handler_id
        .as_deref()
        .unwrap_or_else(|| effect.event.label())
}

pub(in crate::commands) fn pull_request_event_effect_is_default_visible(
    effect: &PullRequestEventEffect,
) -> bool {
    matches!(
        &effect.kind,
        PullRequestEventEffectKind::AddLabels { .. }
            | PullRequestEventEffectKind::OpenPullRequest { .. }
            | PullRequestEventEffectKind::UpdatedTitle { .. }
    )
}

/// Builds the final confirmation prompt from planned create/update and draft state.
pub(in crate::commands) fn pull_request_confirmation_prompt(
    plan: &PullRequestPreview<'_>,
) -> String {
    match plan.existing_pull_request {
        Some(existing) => match (existing.draft, plan.draft) {
            (true, false) => "Update and mark ready?".to_owned(),
            (false, true) => "Update and mark draft?".to_owned(),
            (_, true) => "Update draft?".to_owned(),
            _ => "Update?".to_owned(),
        },
        None if plan.draft => "Create draft?".to_owned(),
        None => "Create?".to_owned(),
    }
}

/// Builds the confirmation prompt for creating an otherwise missing push bookmark.
pub(in crate::commands) fn push_confirmation_prompt(plan: &PushPlan) -> String {
    format!(
        "Create bookmark `{}` at {} and push?",
        plan.bookmark.branch, plan.target_short_commit_id
    )
}

/// Builds the confirmation prompt before forgetting and deleting a managed workspace.
pub(in crate::commands) fn workspace_remove_confirmation_prompt(
    workspace: &WorkspaceEntry,
    display_root: &str,
) -> String {
    format!("Delete workspace `{}` at {display_root}?", workspace.name)
}
