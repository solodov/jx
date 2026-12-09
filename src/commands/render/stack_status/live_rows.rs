use super::*;
use crate::domain::GitLabStackStatusRow;

/// Adapts personal GitLab stack rows without enabling GitHub actions.
pub(super) fn append_gitlab(
    output: &mut PullRequestTableFrame,
    report: &GitLabStackStatusReport,
    entry: &GlobalStackStatusEntry,
    options: StackStatusTableOptions,
) {
    let checkout = checkout(&report.url, &entry.root);
    let rows = report
        .rows
        .iter()
        .map(|row| {
            let people = gitlab_reviewers(row, options.color && row.lifecycle != "draft");
            LiveRow::from(row).render(
                &checkout,
                RequestKind::Merge,
                &entry.local_aliases,
                people,
                options,
            )
        })
        .collect();
    append_stack_status_table(output, rows, "MR", "No stack state", options);
}

/// Adapts all-author survey rows without touching the personal stack state.
pub(super) fn append_survey(
    output: &mut PullRequestTableFrame,
    report: &StackSurveyReport,
    entry: &GlobalStackStatusEntry,
    display_names: &BTreeMap<String, String>,
    options: StackStatusTableOptions,
) {
    let checkout = checkout(&report.url, &entry.root);
    let kind = if report.provider == "gitlab" {
        RequestKind::Merge
    } else {
        RequestKind::Pull
    };
    let rows = report
        .rows
        .iter()
        .map(|row| {
            let author = row.author.as_deref().unwrap_or_default();
            let display_name = match kind {
                RequestKind::Pull => display_names.get(author).map(String::as_str),
                RequestKind::Merge => row.author_display_name.as_deref(),
            };
            let people =
                render_request_author_token(author, display_name, options.color && !row.draft);
            LiveRow::from(row).render(&checkout, kind, &entry.local_aliases, people, options)
        })
        .collect();
    let heading = match kind {
        RequestKind::Merge => "MR",
        RequestKind::Pull => "PR",
    };
    append_stack_status_table(output, rows, heading, "No open requests", options);
}

fn checkout(repository_url: &str, root: &Path) -> RequestCheckout {
    RequestCheckout {
        repository_url: repository_url.to_owned(),
        root: Some(root.to_path_buf()),
    }
}

#[derive(Clone, Copy)]
enum RequestKind {
    Pull,
    Merge,
}

struct LiveRow<'a> {
    number: u64,
    url: &'a str,
    title: &'a str,
    branch: &'a str,
    fork: bool,
    depth: usize,
    draft: bool,
    merged: bool,
    closed: bool,
    mergeability: Option<PullRequestMergeStatus>,
    check: Option<PullRequestCheckStatus>,
    review: Option<(&'static str, PullRequestStatusStyle)>,
}

impl LiveRow<'_> {
    /// Places each available fact in the shared stack table without inventing missing signals.
    fn render(
        self,
        checkout: &RequestCheckout,
        kind: RequestKind,
        aliases: &BTreeMap<String, String>,
        people: String,
        options: StackStatusTableOptions,
    ) -> StackStatusTableRow {
        let color = options.color;
        let style = stack_status_row_style(self.closed, self.draft, color);
        let mergeability = if self.closed || self.merged {
            None
        } else {
            self.mergeability
        };
        let label = match kind {
            RequestKind::Pull => self.number.to_string(),
            RequestKind::Merge => format!("!{}", self.number),
        };
        let pr_cell = stack_status_request_cell(&label, Some(self.url), mergeability, color, style);
        let symbol = request_node_symbol(
            mergeability == Some(PullRequestMergeStatus::Conflicting),
            self.merged,
            self.closed,
            self.draft,
            Default::default(),
        );
        let title = format!(
            "{symbol} {}",
            pull_request_table_title(&one_line(self.title), options.layout)
        );
        let title = if self.merged && color {
            format!("{GREEN_STYLE}{title}{RESET_STYLE}")
        } else {
            title
        };
        let suffix = if self.fork {
            "[fork]".to_owned()
        } else {
            String::new()
        };
        StackStatusTableRow {
            target: Some(RequestRowTarget {
                key: RequestRowKey {
                    checkout: checkout.clone(),
                    number: self.number,
                },
                url: self.url.to_owned(),
                title: self.title.to_owned(),
                action_context: None,
            }),
            depth: self.depth,
            alias_cell: stack_status_alias_cell(aliases.get(self.branch).map(String::as_str)),
            pr_cell: pr_cell.rendered,
            pr_visible_width: pr_cell.visible_width,
            check_cell: render_request_check_cell(self.check, color, style),
            review_cell: render_pull_request_status_cell("Rev", self.review, color, style),
            review_lag: review_lag_cell(None, None),
            title,
            suffix,
            right: people,
            draft: self.draft,
            merged: self.merged,
            closed: self.closed,
            style,
        }
    }
}

impl<'a> From<&'a GitLabStackStatusRow> for LiveRow<'a> {
    fn from(row: &'a GitLabStackStatusRow) -> Self {
        let review = row
            .approvals
            .as_ref()
            .and_then(|approvals| match approvals.approved {
                Some(true) if approvals.approvals_required != Some(0) => {
                    Some(("✓", PullRequestStatusStyle::Approved))
                }
                Some(false) => Some(("?", PullRequestStatusStyle::Waiting)),
                _ => None,
            });
        Self {
            number: row.iid,
            url: &row.url,
            title: &row.title,
            branch: &row.branch,
            fork: false,
            depth: row.depth,
            draft: row.lifecycle == "draft",
            merged: row.lifecycle == "merged",
            closed: row.lifecycle == "closed",
            mergeability: mergeability(row.merge_status.as_deref()),
            check: check_status(row.pipeline_status.as_deref()),
            review,
        }
    }
}

impl<'a> From<&'a StackSurveyRow> for LiveRow<'a> {
    fn from(row: &'a StackSurveyRow) -> Self {
        let review = match row.review_status.as_deref() {
            Some("approved") => Some(("✓", PullRequestStatusStyle::Approved)),
            Some("changes_requested") => Some(("!", PullRequestStatusStyle::Bad)),
            Some("pending" | "review_required" | "review_requested") => {
                Some(("?", PullRequestStatusStyle::Waiting))
            }
            _ => None,
        };
        Self {
            number: row.number,
            url: &row.url,
            title: &row.title,
            branch: &row.branch,
            fork: !row.same_repository,
            depth: row.depth,
            draft: row.draft,
            merged: false,
            closed: false,
            mergeability: mergeability(row.merge_status.as_deref()),
            check: check_status(row.check_status.as_deref()),
            review,
        }
    }
}

/// Lists requested reviewers and actual approvers without inferring individual decisions.
fn gitlab_reviewers(row: &GitLabStackStatusRow, color: bool) -> String {
    if matches!(row.lifecycle, "merged" | "closed" | "locked") {
        return String::new();
    }
    let approvers = row
        .approvals
        .iter()
        .flat_map(|approvals| &approvals.approved_by)
        .map(|approval| &approval.user)
        .collect::<Vec<_>>();
    let approved = approvers
        .iter()
        .map(|user| user.username.as_str())
        .collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();
    row.reviewers
        .iter()
        .filter(|user| !approved.contains(user.username.as_str()))
        .map(|user| (user, ReviewerTokenState::Requested))
        .chain(
            approvers
                .into_iter()
                .map(|user| (user, ReviewerTokenState::Approved)),
        )
        .filter(|(user, _)| seen.insert(user.username.as_str()))
        .map(|(user, state)| {
            render_request_reviewer_token(&user.username, user.name.as_deref(), state, None, color)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Normalizes the API statuses only for the human table, leaving JSON unchanged.
fn check_status(status: Option<&str>) -> Option<PullRequestCheckStatus> {
    match status {
        Some("passing" | "success") => Some(PullRequestCheckStatus::Passing),
        Some("failing" | "failed" | "canceled") => Some(PullRequestCheckStatus::Failing),
        Some(
            "pending"
            | "running"
            | "created"
            | "preparing"
            | "waiting_for_resource"
            | "scheduled"
            | "manual",
        ) => Some(PullRequestCheckStatus::Pending),
        _ => None,
    }
}

fn mergeability(status: Option<&str>) -> Option<PullRequestMergeStatus> {
    match status {
        Some("mergeable") => Some(PullRequestMergeStatus::Mergeable),
        Some("conflict" | "conflicting") => Some(PullRequestMergeStatus::Conflicting),
        _ => None,
    }
}

fn one_line(value: &str) -> String {
    value.replace(char::is_control, " ")
}
