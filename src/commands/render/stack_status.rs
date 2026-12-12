use super::*;
use crate::{domain::PrActionContext, github::PullRequestMergeStatus, repository::PrActionScope};

const STACK_STATUS_PR_WIDTH: usize = PULL_REQUEST_STATUS_PR_WIDTH;
const STACK_STATUS_ALIAS_WIDTH: usize = 3;
const STACK_STATUS_FROM_WIDTH: usize = 10;

/// Draws the same normalized request rows in a dashboard or a one-shot command.
pub(in crate::commands) fn render_stack_status(
    entries: &[GlobalStackStatusEntry],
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
        let report = match &entry.result {
            Ok(report) => report,
            Err(error) => {
                let (label, url) = entry.repository.as_ref().map_or_else(
                    || {
                        (
                            entry.key.as_deref().unwrap_or("repository").to_owned(),
                            None,
                        )
                    },
                    |repository| (repository.slug(), Some(repository.https_url())),
                );
                output.push_repository_heading(&stack_status_repository_header(
                    &label,
                    url.as_deref(),
                    &entry.display_root,
                    None,
                    color,
                ));
                output.push_line(&format!("  error: {error}"));
                continue;
            }
        };
        output.push_repository_heading(&stack_status_repository_header(
            &report.repository.slug,
            Some(&report.repository.https_url()),
            &entry.display_root,
            report.trunk.as_ref(),
            color,
        ));
        append_stack_status_table(
            &mut output,
            entry,
            report,
            StackStatusTableOptions {
                color,
                terminal_width,
                layout,
            },
            display_names,
        );
    }
    output
}

#[derive(Clone, Copy)]
struct StackStatusTableOptions {
    color: bool,
    terminal_width: Option<usize>,
    layout: PullRequestTableLayout,
}

fn append_stack_status_table(
    output: &mut PullRequestTableFrame,
    entry: &GlobalStackStatusEntry,
    report: &StackStatusReport,
    options: StackStatusTableOptions,
    display_names: &BTreeMap<String, String>,
) {
    if report.rows.is_empty() {
        output.push_line("  No stack state");
        return;
    }

    let labels = report
        .rows
        .iter()
        .map(|row| {
            row.value.request.as_ref().map_or_else(
                || clean_text(&row.value.branch),
                |request| request.number.to_string(),
            )
        })
        .collect::<Vec<_>>();
    let ref_width = labels
        .iter()
        .map(|label| label.chars().count())
        .max()
        .unwrap_or(0)
        .max(STACK_STATUS_PR_WIDTH);
    let ages = report
        .rows
        .iter()
        .map(|row| review_lag_cell(row.value.age_since, report.wait_threshold_seconds))
        .collect::<Vec<_>>();
    let lag_width = ages
        .iter()
        .map(|age| age.label.chars().count())
        .max()
        .unwrap_or(0)
        .max(REVIEW_LAG_WIDTH);
    let show_from = report.scope == StackStatusScope::Everyone;
    if !options.color {
        let from = if show_from {
            format!(" {:<STACK_STATUS_FROM_WIDTH$}", "From")
        } else {
            String::new()
        };
        output.push_line(&format!(
            "  {:<alias_width$} {:<ref_width$}{from} Chk Rev {:<lag_width$} Title",
            "JJ",
            report.kind.heading(),
            "Lag",
            alias_width = STACK_STATUS_ALIAS_WIDTH,
        ));
    }
    let display_names = (report.kind == RequestKind::Pull).then_some(display_names);
    let tree_prefixes = stack_status_tree_prefixes(report.rows.iter().map(|row| row.depth));
    for (((row, label), age), tree_prefix) in
        report.rows.iter().zip(labels).zip(ages).zip(tree_prefixes)
    {
        let row = &row.value;
        let paint = StackStatusRowStyle::new(row.lifecycle, options.color);
        let target = row.request.as_ref().map(|request| PrActionContext {
            repository: report.repository.clone(),
            repository_root: Some(entry.root.clone()),
            pr_number: request.number,
            pr_url: request.url.clone(),
            title: row.title.clone(),
            state: row.lifecycle,
            scope: match report.scope {
                StackStatusScope::Mine => PrActionScope::Mine,
                StackStatusScope::Everyone => PrActionScope::Everyone,
            },
            branch: request.source_branch.clone(),
            base_branch: request.target_branch.clone(),
            head_oid: request.head_oid.clone(),
            local_commit_id: None,
            local_change_id: None,
        });
        let alias = stack_status_alias_cell(
            row.request
                .as_ref()
                .filter(|request| !request.same_repository)
                .map_or_else(
                    || entry.local_aliases.get(&row.branch).map(String::as_str),
                    |_| None,
                ),
        );
        let mergeability = if paint.completed() {
            None
        } else {
            row.mergeability
        };
        let reference = stack_status_request_cell(
            &label,
            target.as_ref().map(|target| target.pr_url.as_str()),
            mergeability,
            options.color,
            paint.style,
        );
        let padding = " ".repeat(ref_width.saturating_sub(label.chars().count()));
        let checks = render_request_check_cell(row.check, options.color, paint.style);
        let reviews = render_request_review_cell(row.review, options.color, paint.style);
        let lag = render_review_lag_cell(
            &age,
            lag_width,
            options.color && !paint.closed,
            paint.style,
            paint.draft || paint.completed(),
        );
        let from = if show_from {
            stack_status_from_cell(row.author.as_ref(), paint.active_color, display_names)
        } else {
            String::new()
        };
        let prefix = format!("  {alias} {reference}{padding}{from} {checks} {reviews} {lag} ");
        let title = format!("{tree_prefix}{}", stack_status_title(row, paint, options));
        let suffix = stack_status_labels(row, paint, options.color);
        let reviewers = stack_status_reviewers(row, paint, display_names);
        let line = match options.layout {
            PullRequestTableLayout::Flow => ellipsize_rendered_line(
                &flow_table_row(&prefix, &title, &suffix, &reviewers),
                options.terminal_width,
            ),
            PullRequestTableLayout::FitTerminal => render_elastic_table_row(
                &prefix,
                &title,
                &suffix,
                &reviewers,
                options.terminal_width,
            ),
        };
        output.push_request_line(&style_stack_status_row(line, paint.style), target);
    }
}

#[derive(Clone, Copy)]
struct StackStatusRowStyle {
    closed: bool,
    merged: bool,
    draft: bool,
    color: bool,
    active_color: bool,
    style: &'static str,
}

impl StackStatusRowStyle {
    fn new(lifecycle: RequestLifecycle, color: bool) -> Self {
        let closed = lifecycle == RequestLifecycle::Closed;
        let merged = lifecycle == RequestLifecycle::Merged;
        let draft = lifecycle == RequestLifecycle::Draft;
        Self {
            closed,
            merged,
            draft,
            color,
            active_color: color && !closed && !draft && !merged,
            style: stack_status_row_style(closed, draft, color),
        }
    }

    fn completed(self) -> bool {
        self.closed || self.merged
    }
}

fn stack_status_title(
    row: &StackStatusRow,
    paint: StackStatusRowStyle,
    options: StackStatusTableOptions,
) -> String {
    let title = row.display_title.as_deref().unwrap_or(&row.title).trim();
    let title = clean_text(if title.is_empty() {
        "(untitled)"
    } else {
        title
    });
    let title = match options.layout {
        PullRequestTableLayout::Flow => ellipsize_pull_request_title(&title),
        PullRequestTableLayout::FitTerminal => title,
    };
    let symbol = request_node_symbol(
        row.mergeability == Some(PullRequestMergeStatus::Conflicting),
        paint.merged,
        paint.closed,
        paint.draft,
        row.auto_merge,
    );
    if paint.merged && options.color {
        return format!("{GREEN_STYLE}{symbol} {title}{RESET_STYLE}");
    }
    render_request_node_title(symbol, row.auto_merge, &title, paint.active_color, "")
}

fn stack_status_labels(row: &StackStatusRow, paint: StackStatusRowStyle, color: bool) -> String {
    let mut labels = if paint.merged {
        muted_pull_request_label_chips(&row.labels, color)
    } else if !paint.closed {
        pull_request_label_chips(&row.labels, color, paint.draft)
    } else {
        Vec::new()
    };
    if row
        .request
        .as_ref()
        .is_some_and(|request| !request.same_repository)
    {
        labels.insert(0, "[fork]".to_owned());
    }
    labels.join(pull_request_label_separator(color))
}

/// Fits the author between the request number and status cells, leaving unknown authors blank.
fn stack_status_from_cell(
    author: Option<&StackPerson>,
    color: bool,
    display_names: Option<&BTreeMap<String, String>>,
) -> String {
    let name = author.map_or_else(String::new, |person| {
        render_request_author_token(
            &person.login,
            stack_person_name(person, display_names),
            false,
        )
    });
    let name = ellipsize_rendered_line(&name, Some(STACK_STATUS_FROM_WIDTH));
    let padding = " ".repeat(STACK_STATUS_FROM_WIDTH - rendered_visible_width(&name));
    if color && !name.is_empty() {
        format!(" {BOLD_STYLE}{name}{RESET_STYLE}{padding}")
    } else {
        format!(" {name}{padding}")
    }
}

/// Keeps the right-hand list reserved for review participants.
fn stack_status_reviewers(
    row: &StackStatusRow,
    paint: StackStatusRowStyle,
    display_names: Option<&BTreeMap<String, String>>,
) -> String {
    row.reviewers
        .iter()
        .map(|reviewer| {
            render_request_reviewer_token(
                &reviewer.person.login,
                stack_person_name(&reviewer.person, display_names),
                reviewer.state,
                None,
                paint.color && !paint.draft,
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn stack_person_name<'a>(
    person: &'a StackPerson,
    names: Option<&'a BTreeMap<String, String>>,
) -> Option<&'a str> {
    person
        .display_name
        .as_deref()
        .or_else(|| names.and_then(|names| names.get(&person.login).map(String::as_str)))
}

fn clean_text(value: &str) -> String {
    value.replace(char::is_control, " ")
}

/// Links the request number and colors it by conflict status, never by checks or reviews.
fn stack_status_request_cell(
    label: &str,
    url: Option<&str>,
    mergeability: Option<PullRequestMergeStatus>,
    color: bool,
    style: &str,
) -> String {
    let styled = render_request_mergeability_label(label, mergeability, color, style);
    match url {
        Some(url) => osc8_link(url, &styled),
        None => styled,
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

/// Draws compact connectors from an already ordered depth-first traversal.
fn stack_status_tree_prefixes(depths: impl Iterator<Item = usize>) -> Vec<String> {
    let depths = depths.collect::<Vec<_>>();
    let mut next_depths = Vec::new();
    let mut has_sibling = vec![false; depths.len()];
    for (&depth, has_sibling) in depths.iter().zip(&mut has_sibling).rev() {
        while next_depths.last().is_some_and(|&next| next > depth) {
            next_depths.pop();
        }
        *has_sibling = next_depths.last() == Some(&depth);
        if !*has_sibling {
            next_depths.push(depth);
        }
    }

    let mut ancestors = Vec::new();
    depths
        .into_iter()
        .zip(has_sibling)
        .map(|(depth, has_sibling)| {
            ancestors.truncate(depth);
            let mut prefix = String::new();
            if depth > 0 {
                for &continues in ancestors.iter().skip(1) {
                    prefix.push_str(if continues { "│ " } else { "  " });
                }
                prefix.push_str(if has_sibling { "├ " } else { "└ " });
            }
            ancestors.push(has_sibling);
            prefix
        })
        .collect()
}

fn stack_status_repository_header(
    label: &str,
    url: Option<&str>,
    display_root: &str,
    trunk: Option<&RemoteStatusReport>,
    color: bool,
) -> String {
    let label = url.map_or_else(|| label.to_owned(), |url| osc8_link(url, label));
    let trunk = trunk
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
    let local_ahead = trunk.comparison.remote_behind_by + trunk.local_ahead_by;
    if !trunk.comparison.counts_exact {
        return match (trunk.comparison.state, local_ahead > 0) {
            (StatusState::RemoteAhead | StatusState::Diverged, false) => "behind".to_owned(),
            (StatusState::RemoteAhead | StatusState::Diverged, true) => {
                format!("behind, {} ahead", commit_count_i64(local_ahead))
            }
            (StatusState::UpToDate | StatusState::LocalAhead, false) => "up to date".to_owned(),
            (StatusState::UpToDate | StatusState::LocalAhead, true) => {
                format!("{} ahead", commit_count_i64(local_ahead))
            }
        };
    }

    let github_ahead = trunk.comparison.remote_ahead_by;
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
