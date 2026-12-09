use super::*;
use crate::domain::PrActionContext;

const STACK_STATUS_PR_WIDTH: usize = PULL_REQUEST_STATUS_PR_WIDTH;
const STACK_STATUS_ALIAS_WIDTH: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct GlobalStackStatusEntry {
    pub(in crate::commands) key: Option<String>,
    pub(in crate::commands) root: PathBuf,
    pub(in crate::commands) display_root: String,
    pub(in crate::commands) repository: Option<GitHubRepository>,
    pub(in crate::commands) result: Result<StackStatusReport, String>,
    pub(in crate::commands) local_aliases: BTreeMap<String, String>,
}

/// Status data from each provider, keeping GitHub-specific actions off GitLab rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) enum StackStatusReport {
    GitHub(Box<PullRequestStackStatusReport>),
    GitLab(GitLabStackStatusReport),
    Survey(StackSurveyReport),
}

impl From<PullRequestStackStatusReport> for StackStatusReport {
    fn from(report: PullRequestStackStatusReport) -> Self {
        Self::GitHub(Box::new(report))
    }
}

impl StackStatusReport {
    pub(in crate::commands) fn github(&self) -> Option<&PullRequestStackStatusReport> {
        match self {
            Self::GitHub(report) => Some(report),
            Self::GitLab(_) | Self::Survey(_) => None,
        }
    }

    fn gitlab(&self) -> Option<&GitLabStackStatusReport> {
        match self {
            Self::GitLab(report) => Some(report),
            Self::GitHub(_) | Self::Survey(_) => None,
        }
    }

    fn survey(&self) -> Option<&StackSurveyReport> {
        match self {
            Self::Survey(report) => Some(report),
            Self::GitHub(_) | Self::GitLab(_) => None,
        }
    }

    pub(in crate::commands) fn status_count(&self) -> usize {
        match self {
            Self::GitHub(report) => report.statuses.len(),
            Self::GitLab(report) => report.rows.len(),
            Self::Survey(report) => report.rows.len(),
        }
    }
}

impl GlobalStackStatusEntry {
    pub(in crate::commands) fn current(
        root: PathBuf,
        report: &PullRequestStackStatusReport,
    ) -> Self {
        Self {
            key: None,
            display_root: root.display().to_string(),
            root,
            repository: Some(GitHubRepository {
                owner: report.repository.github_slug_owner().to_owned(),
                name: report.repository.github_slug_name().to_owned(),
            }),
            result: Ok(report.clone().into()),
            local_aliases: BTreeMap::new(),
        }
    }

    pub(in crate::commands) fn gitlab(
        key: Option<String>,
        root: PathBuf,
        display_root: String,
        result: Result<GitLabStackStatusReport, String>,
    ) -> Self {
        Self {
            key,
            root,
            display_root,
            repository: None,
            result: result.map(StackStatusReport::GitLab),
            local_aliases: BTreeMap::new(),
        }
    }

    /// Builds a repository entry for the read-only all-author survey.
    pub(in crate::commands) fn survey(
        key: Option<String>,
        root: PathBuf,
        display_root: String,
        result: Result<StackSurveyReport, String>,
    ) -> Self {
        Self {
            key,
            root,
            display_root,
            repository: None,
            result: result.map(StackStatusReport::Survey),
            local_aliases: BTreeMap::new(),
        }
    }
}

/// Renders stack status with compact local change aliases and structured PR targets for keyboard actions.
pub(in crate::commands) fn render_stack_status(
    report: &PullRequestStackStatusReport,
    repository_root: &Path,
    local_aliases: &BTreeMap<String, String>,
    color: bool,
    terminal_width: Option<usize>,
    layout: PullRequestTableLayout,
    display_names: &BTreeMap<String, String>,
) -> PullRequestTableFrame {
    let mut output = PullRequestTableFrame::default();
    output.push_line(&stack_status_repository_header(
        &report.repository.github_slug,
        Some(&report.repository.github_url),
        &repository_root.display().to_string(),
        Some(report),
        color,
    ));
    append_stack_status_report(
        &mut output,
        report,
        repository_root,
        local_aliases,
        StackStatusTableOptions {
            color,
            indent: 0,
            terminal_width,
            layout,
        },
        display_names,
    );
    output
}

/// Renders grouped PR targets using each entry's checkout, not the dashboard's launch directory.
pub(in crate::commands) fn render_global_stack_status(
    entries: &[GlobalStackStatusEntry],
    _total_repositories: usize,
    _current_dir: &Path,
    color: bool,
    terminal_width: Option<usize>,
    layout: PullRequestTableLayout,
    display_names: &BTreeMap<String, String>,
) -> PullRequestTableFrame {
    let mut output = PullRequestTableFrame::default();
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            output.push_line("");
        }
        if let Ok(StackStatusReport::Survey(report)) = &entry.result {
            output.push_line(&stack_status_repository_header(
                &report.repository,
                Some(&report.url),
                &entry.display_root,
                None,
                color,
            ));
            append_stack_survey(&mut output, report, terminal_width);
            continue;
        }
        if let Ok(StackStatusReport::GitLab(report)) = &entry.result {
            output.push_line(&stack_status_repository_header(
                &report.project,
                Some(&report.url),
                &entry.display_root,
                None,
                color,
            ));
            append_gitlab_stack_status_report(
                &mut output,
                report,
                &entry.local_aliases,
                terminal_width,
            );
            continue;
        }
        let (label, url) = entry
            .repository
            .as_ref()
            .map(|repository| (repository.slug(), Some(repository.https_url())))
            .unwrap_or_else(|| {
                (
                    entry.key.clone().unwrap_or_else(|| "repository".to_owned()),
                    None,
                )
            });
        output.push_line(&stack_status_repository_header(
            &label,
            url.as_deref(),
            &entry.display_root,
            entry
                .result
                .as_ref()
                .ok()
                .and_then(StackStatusReport::github),
            color,
        ));
        match &entry.result {
            Ok(StackStatusReport::GitHub(report)) => append_stack_status_report(
                &mut output,
                report,
                &entry.root,
                &entry.local_aliases,
                StackStatusTableOptions {
                    color,
                    indent: 2,
                    terminal_width,
                    layout,
                },
                display_names,
            ),
            Ok(StackStatusReport::GitLab(_) | StackStatusReport::Survey(_)) => {
                unreachable!("these reports use their own rows")
            }
            Err(error) => output.push_line(&format!("  error: {error}")),
        }
    }
    output
}

fn append_stack_survey(
    output: &mut PullRequestTableFrame,
    report: &StackSurveyReport,
    terminal_width: Option<usize>,
) {
    if report.rows.is_empty() {
        output.push_line("  No open requests");
        return;
    }
    let (heading, symbol, check_heading) = if report.provider == "gitlab" {
        ("MR", "!", "Pipeline")
    } else {
        ("PR", "#", "Checks")
    };
    let number_width = report
        .rows
        .iter()
        .map(|row| row.number.to_string().len() + 1)
        .max()
        .unwrap_or(2);
    let author_width = report
        .rows
        .iter()
        .filter_map(|row| row.author.as_ref())
        .map(|author| author.chars().count() + 1)
        .max()
        .unwrap_or(0)
        .max(6);
    output.push_line(&format!(
        "  {heading:<number_width$} {:<author_width$} {check_heading:<9} {:<17} Title",
        "Author", "Review"
    ));
    for row in &report.rows {
        let number = format!("{symbol}{}", row.number);
        let number_link = osc8_link(&row.url, &number);
        let author = row
            .author
            .as_ref()
            .map(|author| format!("@{author}"))
            .unwrap_or_else(|| "unknown".to_owned());
        let draft = if row.draft { "[draft] " } else { "" };
        let line = format!(
            "  {number_link}{:padding$} {author:<author_width$} {:<9} {:<17} {}{draft}{} ({} → {})",
            "",
            row.check_status.as_deref().unwrap_or("unknown"),
            row.review_status.as_deref().unwrap_or("unknown"),
            "  ".repeat(row.depth),
            row.title.replace(char::is_control, " "),
            row.branch,
            row.target_branch,
            padding = number_width.saturating_sub(number.len()),
        );
        output.push_line(&ellipsize_rendered_line(&line, terminal_width));
    }
}

fn append_gitlab_stack_status_report(
    output: &mut PullRequestTableFrame,
    report: &GitLabStackStatusReport,
    aliases: &BTreeMap<String, String>,
    terminal_width: Option<usize>,
) {
    if report.rows.is_empty() {
        output.push_line("  No stack state");
        return;
    }
    let mr_width = report
        .rows
        .iter()
        .map(|row| row.iid.to_string().len() + 1)
        .max()
        .unwrap_or(2);
    output.push_line(&format!(
        "  JJ  {:<mr_width$} {:<9} {:<10} Title",
        "MR", "Pipeline", "Review"
    ));
    for row in &report.rows {
        let mr = format!("!{}", row.iid);
        let link = osc8_link(&row.url, &mr);
        let alias = stack_status_alias_cell(aliases.get(&row.branch).map(String::as_str));
        let review = match row
            .approvals
            .as_ref()
            .and_then(|approvals| approvals.approved)
        {
            Some(true)
                if row
                    .approvals
                    .as_ref()
                    .and_then(|approval| approval.approvals_required)
                    == Some(0) =>
            {
                "not needed"
            }
            Some(true) => "approved",
            Some(false) => "pending",
            None => "unknown",
        };
        let lifecycle = if row.lifecycle == "open" {
            String::new()
        } else {
            format!("[{}] ", row.lifecycle)
        };
        let line = format!(
            "  {alias} {link}{:padding$} {:<9} {:<10} {}{lifecycle}{} ({} → {})",
            "",
            row.pipeline_status.as_deref().unwrap_or("unknown"),
            review,
            "  ".repeat(row.depth),
            row.title,
            row.branch,
            row.target_branch,
            padding = mr_width.saturating_sub(mr.len()),
        );
        output.push_line(&ellipsize_rendered_line(&line, terminal_width));
    }
}

pub(in crate::commands) fn render_stack_status_json(entries: &[GlobalStackStatusEntry]) -> String {
    let output = StackStatusJson {
        command: "stack-status",
        version: 1,
        repositories: entries
            .iter()
            .map(StackStatusRepositoryJson::from)
            .collect(),
    };
    let mut rendered = serde_json::to_string_pretty(&output)
        .expect("stack status JSON contains only serializable values");
    rendered.push('\n');
    rendered
}

struct StackStatusTableOptions {
    color: bool,
    indent: usize,
    terminal_width: Option<usize>,
    layout: PullRequestTableLayout,
}

fn append_stack_status_report(
    output: &mut PullRequestTableFrame,
    report: &PullRequestStackStatusReport,
    repository_root: &Path,
    local_aliases: &BTreeMap<String, String>,
    options: StackStatusTableOptions,
    display_names: &BTreeMap<String, String>,
) {
    let StackStatusTableOptions {
        color,
        indent,
        terminal_width,
        layout,
    } = options;
    let indent = " ".repeat(indent);
    let visible_snapshot = visible_stack_status_snapshot(report);
    if visible_snapshot.nodes.is_empty() {
        output.push_line(&format!("{indent}No stack state"));
        return;
    }

    let rows = stack_status_table_rows(
        report,
        repository_root,
        &visible_snapshot,
        local_aliases,
        color,
        layout,
        display_names,
    );
    let pr_width = rows
        .iter()
        .map(|row| row.pr_visible_width)
        .max()
        .unwrap_or(0)
        .max(STACK_STATUS_PR_WIDTH);
    if !color {
        output.push_line(&format!(
            "{indent}{:<alias_width$} {:<pr_width$} Chk Rev {:<lag_width$} Title",
            "JJ",
            "PR",
            "Lag",
            alias_width = STACK_STATUS_ALIAS_WIDTH,
            pr_width = pr_width,
            lag_width = REVIEW_LAG_WIDTH,
        ));
    }
    for row in rows {
        let pr_padding = " ".repeat(pr_width.saturating_sub(row.pr_visible_width));
        let review_lag = render_review_lag_cell(
            &row.review_lag,
            color && !row.closed,
            row.style,
            row.draft || row.merged || row.closed,
        );
        let prefix = format!(
            "{indent}{} {}{} {} {} {} ",
            row.alias_cell, row.pr_cell, pr_padding, row.check_cell, row.review_cell, review_lag,
        );
        let line = match layout {
            PullRequestTableLayout::Flow => ellipsize_rendered_line(
                &flow_table_row(&prefix, &row.title, &row.suffix, &row.right),
                terminal_width,
            ),
            PullRequestTableLayout::FitTerminal => render_elastic_table_row(
                &prefix,
                &row.title,
                &row.suffix,
                &row.right,
                terminal_width,
            ),
        };
        output.push_pr_line(&style_stack_status_row(line, row.style), row.action_context);
    }
}

struct StackStatusTableRow {
    action_context: Option<PrActionContext>,
    alias_cell: String,
    pr_cell: String,
    pr_visible_width: usize,
    check_cell: String,
    review_cell: String,
    review_lag: ReviewLagCell,
    title: String,
    suffix: String,
    right: String,
    draft: bool,
    merged: bool,
    closed: bool,
    style: &'static str,
}

fn stack_status_table_rows(
    report: &PullRequestStackStatusReport,
    repository_root: &Path,
    snapshot: &PullRequestStackSnapshot,
    local_aliases: &BTreeMap<String, String>,
    color: bool,
    layout: PullRequestTableLayout,
    display_names: &BTreeMap<String, String>,
) -> Vec<StackStatusTableRow> {
    snapshot
        .rows_oldest_first()
        .into_iter()
        .map(|row| {
            let pull_request_number = row.node.pull_request_number();
            let status = pull_request_number.and_then(|number| report.statuses.get(&number));
            let merged = stack_status_row_is_merged(row.node, status);
            let closed = stack_status_row_is_closed(status, merged);
            let draft = stack_status_row_is_draft(row.node, status, merged, closed);
            let style = stack_status_row_style(closed, draft, color);
            let pr_cell = stack_status_pr_cell(report, &row, status, color, style);
            let review_lag =
                pull_request_stack_review_lag(status, report.review_wait_threshold_seconds);
            let title = stack_status_title(StackStatusTitleContext {
                row: &row,
                status,
                draft,
                merged,
                closed,
                color,
                layout,
                display_names,
            });
            StackStatusTableRow {
                action_context: stack_status_action_context(
                    report,
                    repository_root,
                    row.node,
                    status,
                ),
                alias_cell: stack_status_alias_cell(
                    local_aliases.get(&row.node.branch).map(String::as_str),
                ),
                pr_visible_width: pr_cell.visible_width,
                pr_cell: pr_cell.rendered,
                check_cell: pull_request_check_cell(status, color, style),
                review_cell: pull_request_review_cell(status, color, style),
                review_lag,
                title: title.title,
                suffix: title.suffix,
                right: title.right,
                draft,
                merged,
                closed,
                style,
            }
        })
        .collect()
}

/// Keeps full PR facts even when the corresponding rendered row is truncated or styled.
fn stack_status_action_context(
    report: &PullRequestStackStatusReport,
    repository_root: &Path,
    node: &PullRequestStackNode,
    status: Option<&PullRequestStatusRecord>,
) -> Option<PrActionContext> {
    let number = node.pull_request_number()?;
    Some(PrActionContext {
        repository: GitHubRepository {
            owner: report.repository.github_slug_owner().to_owned(),
            name: report.repository.github_slug_name().to_owned(),
        },
        repository_root: Some(repository_root.to_path_buf()),
        pr_number: number,
        pr_url: stack_status_pull_request_url(report, node, status, number),
        title: status
            .map(|status| status.title.clone())
            .unwrap_or_else(|| node.title.clone()),
        branch: status
            .map(|status| status.head_branch.clone())
            .unwrap_or_else(|| node.branch.clone()),
        base_branch: status
            .map(|status| status.base_branch.clone())
            .unwrap_or_else(|| node.base_branch.clone()),
        head_oid: status.and_then(|status| status.latest_commit_oid.clone()),
        local_commit_id: None,
        local_change_id: None,
    })
}

struct StackStatusPrCell {
    rendered: String,
    visible_width: usize,
}

/// Links the PR number while sharing mergeability styling with the review inbox.
fn stack_status_pr_cell(
    report: &PullRequestStackStatusReport,
    row: &PullRequestStackRow<'_>,
    status: Option<&PullRequestStatusRecord>,
    color: bool,
    restore_style: &str,
) -> StackStatusPrCell {
    let target = row
        .node
        .pull_request_number()
        .map(|number| number.to_string())
        .unwrap_or_else(|| row.node.branch.clone());
    let styled_target = pull_request_mergeability_label(&target, status, color, restore_style);
    let rendered_target = row.node.pull_request_number().map_or_else(
        || styled_target.clone(),
        |number| {
            osc8_link(
                &stack_status_pull_request_url(report, row.node, status, number),
                &styled_target,
            )
        },
    );
    StackStatusPrCell {
        rendered: rendered_target,
        visible_width: target.chars().count(),
    }
}

/// Pads neutral aliases to three columns without displaying an ambiguous truncated prefix.
fn stack_status_alias_cell(alias: Option<&str>) -> String {
    let alias = alias.unwrap_or_default();
    let label = if alias.chars().count() > STACK_STATUS_ALIAS_WIDTH {
        "…"
    } else {
        alias
    };
    format!("{label:<width$}", width = STACK_STATUS_ALIAS_WIDTH)
}

fn compact_stack_prefix(prefix: &str) -> String {
    prefix
        .replace("│  ", "│ ")
        .replace("   ", "  ")
        .replace("├─ ", "├ ")
        .replace("└─ ", "└ ")
}

fn stack_status_pull_request_url(
    report: &PullRequestStackStatusReport,
    node: &PullRequestStackNode,
    status: Option<&PullRequestStatusRecord>,
    number: u64,
) -> String {
    status
        .and_then(|status| status.url.clone())
        .or_else(|| {
            node.pull_request
                .as_ref()
                .and_then(|pull_request| pull_request.url.clone())
        })
        .unwrap_or_else(|| format!("{}/pull/{number}", report.repository.github_url))
}

fn stack_status_row_is_merged(
    node: &PullRequestStackNode,
    status: Option<&PullRequestStatusRecord>,
) -> bool {
    status.map_or(node.merged, |status| status.merged)
}

fn stack_status_row_is_closed(status: Option<&PullRequestStatusRecord>, merged: bool) -> bool {
    !merged && status.is_some_and(|status| status.closed)
}

fn stack_status_row_is_draft(
    node: &PullRequestStackNode,
    status: Option<&PullRequestStatusRecord>,
    merged: bool,
    closed: bool,
) -> bool {
    !merged && !closed && status.map_or(node.draft, |status| status.draft)
}

struct StackStatusTitleParts {
    title: String,
    suffix: String,
    right: String,
}

struct StackStatusTitleContext<'a> {
    row: &'a PullRequestStackRow<'a>,
    status: Option<&'a PullRequestStatusRecord>,
    draft: bool,
    merged: bool,
    closed: bool,
    color: bool,
    layout: PullRequestTableLayout,
    display_names: &'a BTreeMap<String, String>,
}

fn stack_status_title(context: StackStatusTitleContext<'_>) -> StackStatusTitleParts {
    let StackStatusTitleContext {
        row,
        status,
        draft,
        merged,
        closed,
        color,
        layout,
        display_names,
    } = context;
    let title = pull_request_table_title(
        status
            .map(|status| status.title.trim())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| row.node.display_title()),
        layout,
    );
    if merged || closed {
        let label_chips = if merged {
            status
                .map(|status| muted_pull_request_label_chips(&status.labels, color))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let title = if merged {
            if color {
                format!("{GREEN_STYLE}● {title}{RESET_STYLE}")
            } else {
                format!("● {title}")
            }
        } else {
            format!("⊖ {title}")
        };
        let reviewer_tokens = if merged {
            status
                .map(|status| pull_request_completed_reviewer_tokens(status, color, display_names))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let prefix = compact_stack_prefix(&row.prefix);
        return StackStatusTitleParts {
            title: format!("{prefix}{title}"),
            suffix: stack_status_label_suffix(label_chips, color),
            right: reviewer_tokens.join(", "),
        };
    }

    let label_chips = status
        .map(|status| pull_request_label_chips(&status.labels, color, draft))
        .unwrap_or_default();
    let reviewer_tokens = status
        .map(|status| pull_request_reviewer_tokens(status, color && !draft, display_names))
        .unwrap_or_default();
    let prefix = compact_stack_prefix(&row.prefix);
    let node_title = pull_request_node_title_with_restore(status, draft, &title, color, "");
    StackStatusTitleParts {
        title: format!("{prefix}{node_title}"),
        suffix: stack_status_label_suffix(label_chips, color),
        right: reviewer_tokens.join(", "),
    }
}

fn pull_request_table_title(title: &str, layout: PullRequestTableLayout) -> String {
    match layout {
        PullRequestTableLayout::Flow => ellipsize_pull_request_title(title),
        PullRequestTableLayout::FitTerminal => title.to_owned(),
    }
}

fn stack_status_label_suffix(label_chips: Vec<String>, color: bool) -> String {
    label_chips.join(pull_request_label_separator(color))
}

fn stack_status_repository_header(
    label: &str,
    url: Option<&str>,
    display_root: &str,
    report: Option<&PullRequestStackStatusReport>,
    color: bool,
) -> String {
    let label = url.map_or_else(|| label.to_owned(), |url| osc8_link(url, label));
    let trunk = report
        .and_then(|report| report.trunk.as_ref())
        .map(|trunk| format!("  ({})", stack_status_trunk_summary(trunk)))
        .unwrap_or_default();
    if color {
        format!("{BOLD_STYLE}{label}{RESET_STYLE}{DIM_STYLE}  {display_root}{trunk}{RESET_STYLE}")
    } else {
        format!("{label}  {display_root}{trunk}")
    }
}

fn stack_status_trunk_summary(trunk: &RemoteStatusReport) -> String {
    format!(
        "{}/{} {}",
        trunk.name,
        trunk.branch,
        stack_status_trunk_delta(trunk)
    )
}

fn stack_status_trunk_delta(trunk: &RemoteStatusReport) -> String {
    let local_ahead = trunk.comparison.github_behind_by + trunk.local_ahead_by;
    if !trunk.comparison.counts_exact {
        return match (trunk.comparison.state, local_ahead > 0) {
            (StatusState::GithubAhead | StatusState::Diverged, false) => "behind".to_owned(),
            (StatusState::GithubAhead | StatusState::Diverged, true) => {
                format!("behind, {} ahead", commit_count_i64(local_ahead))
            }
            (StatusState::UpToDate | StatusState::LocalAhead, false) => "up to date".to_owned(),
            (StatusState::UpToDate | StatusState::LocalAhead, true) => {
                format!("{} ahead", commit_count_i64(local_ahead))
            }
        };
    }

    let github_ahead = trunk.comparison.github_ahead_by;
    match (github_ahead > 0, local_ahead > 0) {
        (true, false) => format!("{} behind", commit_count_i64(github_ahead)),
        (false, true) => format!("{} ahead", commit_count_i64(local_ahead)),
        (true, true) => format!(
            "diverged: {} behind, {} ahead",
            commit_count_i64(github_ahead),
            commit_count_i64(local_ahead),
        ),
        (false, false) => "up to date".to_owned(),
    }
}

fn visible_stack_status_snapshot(
    report: &PullRequestStackStatusReport,
) -> PullRequestStackSnapshot {
    let visible_branches = report
        .snapshot
        .nodes
        .iter()
        .map(|node| node.branch.clone())
        .collect::<BTreeSet<_>>();
    let nodes = report
        .snapshot
        .nodes
        .iter()
        .filter(|node| visible_branches.contains(node.branch.as_str()))
        .cloned()
        .map(|mut node| {
            if node
                .parent_branch
                .as_ref()
                .is_some_and(|parent| !visible_branches.contains(parent))
            {
                node.parent_branch = None;
                node.parent_pull_request = None;
            }
            node
        })
        .collect::<Vec<_>>();
    let current_branch = report
        .snapshot
        .current_branch
        .as_ref()
        .filter(|branch| visible_branches.contains(*branch))
        .cloned();
    let current_pull_request = report.snapshot.current_pull_request.filter(|number| {
        nodes
            .iter()
            .any(|node| node.pull_request_number() == Some(*number))
    });

    PullRequestStackSnapshot {
        nodes,
        current_branch,
        current_pull_request,
    }
}

fn lifecycle_label(
    node: &PullRequestStackNode,
    status: Option<&PullRequestStatusRecord>,
) -> &'static str {
    match status {
        Some(status) if status.merged => "merged",
        Some(status) if status.closed => "closed",
        Some(status) if status.draft => "draft",
        Some(_) => "ready",
        None if node.merged => "merged",
        None if node.draft => "draft",
        None if node.pull_request_number().is_some() => "unknown",
        None => "no-pr",
    }
}

/// Retains lifecycle styling without spreading merge conflicts across other columns.
fn stack_status_row_style(closed: bool, draft: bool, color: bool) -> &'static str {
    if !color {
        ""
    } else if closed {
        PASTEL_BLUE_STYLE
    } else if draft {
        DRAFT_ROW_STYLE
    } else {
        ""
    }
}

fn style_stack_status_row(line: String, style: &str) -> String {
    if style.is_empty() {
        line
    } else {
        format!("{style}{line}{RESET_STYLE}")
    }
}

#[derive(serde::Serialize)]
struct StackStatusJson {
    command: &'static str,
    version: u8,
    repositories: Vec<StackStatusRepositoryJson>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StackStatusRepositoryJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trunk: Option<StackStatusTrunkJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pull_requests: Vec<StackStatusPullRequestJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    merge_requests: Vec<crate::domain::GitLabStackStatusRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    requests: Option<Vec<StackSurveyRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl From<&GlobalStackStatusEntry> for StackStatusRepositoryJson {
    fn from(entry: &GlobalStackStatusEntry) -> Self {
        let report = entry.result.as_ref().ok();
        let github = report.and_then(StackStatusReport::github);
        let gitlab = report.and_then(StackStatusReport::gitlab);
        let survey = report.and_then(StackStatusReport::survey);
        Self {
            key: entry.key.clone(),
            root: entry.root.display().to_string(),
            repository: survey
                .map(|report| report.repository.clone())
                .or_else(|| gitlab.map(|report| report.project.clone()))
                .or_else(|| entry.repository.as_ref().map(GitHubRepository::slug)),
            url: survey
                .map(|report| report.url.clone())
                .or_else(|| gitlab.map(|report| report.url.clone()))
                .or_else(|| entry.repository.as_ref().map(GitHubRepository::https_url)),
            trunk: github
                .and_then(|report| report.trunk.as_ref())
                .map(StackStatusTrunkJson::from),
            pull_requests: github
                .map(stack_status_pull_requests_json)
                .unwrap_or_default(),
            provider: survey
                .map(|report| report.provider)
                .or_else(|| gitlab.map(|_| "gitlab")),
            merge_requests: gitlab.map(|report| report.rows.clone()).unwrap_or_default(),
            requests: survey.map(|report| report.rows.clone()),
            error: entry.result.as_ref().err().cloned(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StackStatusTrunkJson {
    remote: String,
    branch: String,
    url: String,
    github_url: String,
    local_trunk_sha: String,
    local_trunk_short_sha: String,
    local_ahead_by: i64,
    state: &'static str,
    github_ahead_by: i64,
    github_behind_by: i64,
    counts_exact: bool,
}

impl From<&RemoteStatusReport> for StackStatusTrunkJson {
    fn from(trunk: &RemoteStatusReport) -> Self {
        Self {
            remote: trunk.name.clone(),
            branch: trunk.branch.clone(),
            url: trunk.url.clone(),
            github_url: trunk.github_url.clone(),
            local_trunk_sha: trunk.local_trunk_sha.clone(),
            local_trunk_short_sha: trunk.local_trunk_short_sha.clone(),
            local_ahead_by: trunk.local_ahead_by,
            state: trunk.comparison.label(),
            github_ahead_by: trunk.comparison.github_ahead_by,
            github_behind_by: trunk.comparison.github_behind_by,
            counts_exact: trunk.comparison.counts_exact,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StackStatusPullRequestJson {
    number: u64,
    title: String,
    branch: String,
    base_branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    lifecycle: &'static str,
    check_status: &'static str,
    merge_status: &'static str,
    review_status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    auto_merge_status: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labels: Vec<StackStatusLabelJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    requested_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    suggested_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    approved_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    changes_requested_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    commented_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    addressed_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reviewer_responses: Vec<StackStatusResponseJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    dismissed_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    requested_teams: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_commit_oid: Option<String>,
    local: bool,
    current: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StackStatusLabelJson {
    name: String,
    color: String,
}

impl From<&PullRequestLabel> for StackStatusLabelJson {
    fn from(label: &PullRequestLabel) -> Self {
        Self {
            name: label.name.clone(),
            color: label.color.clone(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StackStatusResponseJson {
    reviewer: String,
    responded_at: String,
}

impl From<&PullRequestReviewerResponse> for StackStatusResponseJson {
    fn from(response: &PullRequestReviewerResponse) -> Self {
        Self {
            reviewer: response.reviewer.clone(),
            responded_at: response.responded_at.clone(),
        }
    }
}

fn stack_status_auto_merge_status_label(status: &PullRequestStatusRecord) -> Option<&'static str> {
    (!status.auto_merge_status.is_not_configured()).then(|| status.auto_merge_status.label())
}

fn stack_status_pull_requests_json(
    report: &PullRequestStackStatusReport,
) -> Vec<StackStatusPullRequestJson> {
    visible_stack_status_snapshot(report)
        .rows_oldest_first()
        .into_iter()
        .filter_map(|row| {
            let node = row.node;
            let number = node.pull_request_number()?;
            let status = report.statuses.get(&number);
            Some(StackStatusPullRequestJson {
                number,
                title: status
                    .map(|status| status.title.clone())
                    .unwrap_or_else(|| node.title.clone()),
                branch: status
                    .map(|status| status.head_branch.clone())
                    .unwrap_or_else(|| node.branch.clone()),
                base_branch: status
                    .map(|status| status.base_branch.clone())
                    .unwrap_or_else(|| node.base_branch.clone()),
                url: status.and_then(|status| status.url.clone()).or_else(|| {
                    node.pull_request
                        .as_ref()
                        .and_then(|pull_request| pull_request.url.clone())
                }),
                lifecycle: lifecycle_label(node, status),
                check_status: status
                    .map(|status| status.check_status.label())
                    .unwrap_or("unknown"),
                merge_status: status
                    .map(|status| status.merge_status.label())
                    .unwrap_or("unknown"),
                review_status: status
                    .map(|status| status.review_status.label())
                    .unwrap_or("unknown"),
                auto_merge_status: status.and_then(stack_status_auto_merge_status_label),
                labels: status
                    .map(|status| {
                        status
                            .labels
                            .iter()
                            .map(StackStatusLabelJson::from)
                            .collect()
                    })
                    .unwrap_or_default(),
                requested_users: status
                    .map(|status| status.requested_reviewers.users.clone())
                    .unwrap_or_default(),
                suggested_users: status
                    .map(|status| status.suggested_reviewers.clone())
                    .unwrap_or_default(),
                approved_users: status
                    .map(|status| status.approved_reviewers.clone())
                    .unwrap_or_default(),
                changes_requested_users: status
                    .map(|status| status.changes_requested_reviewers.clone())
                    .unwrap_or_default(),
                commented_users: status
                    .map(|status| status.commented_reviewers.clone())
                    .unwrap_or_default(),
                addressed_users: status
                    .map(|status| status.addressed_reviewers.clone())
                    .unwrap_or_default(),
                reviewer_responses: status
                    .map(|status| {
                        status
                            .reviewer_responses
                            .iter()
                            .map(StackStatusResponseJson::from)
                            .collect()
                    })
                    .unwrap_or_default(),
                dismissed_users: status
                    .map(|status| status.dismissed_reviewers.clone())
                    .unwrap_or_default(),
                requested_teams: status
                    .map(|status| status.requested_reviewers.teams.clone())
                    .unwrap_or_default(),
                latest_commit_oid: status.and_then(|status| status.latest_commit_oid.clone()),
                local: node.is_local,
                current: node.is_current,
            })
        })
        .collect()
}

trait RepositorySummaryExt {
    fn github_slug_owner(&self) -> &str;
    fn github_slug_name(&self) -> &str;
}

impl RepositorySummaryExt for RepositorySummary {
    fn github_slug_owner(&self) -> &str {
        self.github_slug
            .split_once('/')
            .map_or("", |(owner, _)| owner)
    }

    fn github_slug_name(&self) -> &str {
        self.github_slug
            .split_once('/')
            .map_or("", |(_, name)| name)
    }
}
