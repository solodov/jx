use super::*;
use crate::domain::{PrActionContext, ReviewRequestState};
use crate::github::PullRequestReviewerMention;

const JX_DISMISSAL_LABEL_COLOR: &str = "5319e7";
const UNCLAIMED_PICKUP_THRESHOLD_SECONDS: u64 = 4 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct ReviewRequestsView {
    pub(in crate::commands) viewer: String,
    pub(in crate::commands) repositories: Vec<ReviewRequestRepositoryView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct ReviewRequestRepositoryView {
    pub(in crate::commands) repository: RequestRepository,
    pub(in crate::commands) layout_key: Option<String>,
    pub(in crate::commands) root: Option<PathBuf>,
    pub(in crate::commands) display_root: Option<String>,
    pub(in crate::commands) rows: Vec<ReviewRequestRowView>,
    pub(in crate::commands) external: bool,
    pub(in crate::commands) review_wait_threshold_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct ReviewRequestRowView {
    pub(in crate::commands) status: PullRequestStatusRecord,
    pub(in crate::commands) state: ReviewRequestState,
    pub(in crate::commands) viewer_signal: ReviewRequestViewerSignal,
    pub(in crate::commands) lag_since_unix: Option<i64>,
    pub(in crate::commands) dismissal: Option<ReviewRequestDismissalView>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::commands) enum ReviewRequestViewerSignal {
    #[default]
    None,
    DismissedApproval,
    Unclaimed,
}

impl ReviewRequestViewerSignal {
    fn label(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::DismissedApproval => Some("dismissed_approval"),
            Self::Unclaimed => Some("unclaimed"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::commands) struct ReviewRequestDismissalView {
    pub(in crate::commands) source: String,
    pub(in crate::commands) reason: String,
}

/// Renders repository groups with self-labeling colored cells or headings and plain symbols.
pub(in crate::commands) fn render_review_requests(
    view: &ReviewRequestsView,
    color: bool,
    terminal_width: Option<usize>,
    layout: PullRequestTableLayout,
    display_names: &BTreeMap<String, String>,
) -> PullRequestTableFrame {
    let mut output = PullRequestTableFrame::default();
    append_review_requests(
        &mut output,
        view,
        color,
        terminal_width,
        layout,
        display_names,
    );
    output
}

/// Appends another host's rows with its own viewer and display names.
pub(in crate::commands) fn append_review_requests(
    output: &mut PullRequestTableFrame,
    view: &ReviewRequestsView,
    color: bool,
    terminal_width: Option<usize>,
    layout: PullRequestTableLayout,
    display_names: &BTreeMap<String, String>,
) {
    for repository in &view.repositories {
        if !output.text.is_empty() {
            output.push_line("");
        }
        output.push_repository_heading(&review_repository_header(repository, color));
        if !color {
            output.push_line(&format!(
                "  {pr:<pr_width$} Chk Rev {:<lag_width$} Title",
                "Lag",
                pr = "PR",
                pr_width = PULL_REQUEST_STATUS_PR_WIDTH,
                lag_width = REVIEW_LAG_WIDTH,
            ));
        }
        for row in &repository.rows {
            output.push_request_line(
                &review_request_row(
                    repository,
                    row,
                    &view.viewer,
                    color,
                    terminal_width,
                    layout,
                    display_names,
                ),
                Some(PrActionContext::from_hosted_status(
                    repository.repository.clone(),
                    repository.root.clone(),
                    &row.status,
                )),
            );
        }
    }
}

/// Renders review requests as a stable JSON data-provider surface for external selectors.
pub(in crate::commands) fn render_review_requests_json(
    view: &ReviewRequestsView,
    display_names: &BTreeMap<String, String>,
) -> String {
    let output = ReviewRequestsJson {
        command: "review",
        version: 1,
        viewer: ReviewViewerJson::new(&view.viewer, display_names),
        display_names: display_names.clone(),
        pull_requests: view
            .repositories
            .iter()
            .flat_map(|repository| {
                repository
                    .rows
                    .iter()
                    .map(move |row| ReviewPullRequestJson::from_row(repository, row))
            })
            .collect(),
    };
    let mut rendered = serde_json::to_string_pretty(&output)
        .expect("review JSON contains only serializable values");
    rendered.push('\n');
    rendered
}

/// Version 2 uses a viewer per host and host-qualified request rows.
pub(in crate::commands) fn render_review_requests_json_v2<'a>(
    inboxes: impl IntoIterator<
        Item = (
            &'a str,
            &'a ReviewRequestsView,
            &'a BTreeMap<String, String>,
        ),
    >,
    errors: &BTreeMap<String, String>,
) -> String {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct HostedRow<'a> {
        host: &'a str,
        #[serde(flatten)]
        request: ReviewPullRequestJson,
    }

    let mut viewers = BTreeMap::new();
    let mut display_names_by_host = BTreeMap::new();
    let mut pull_requests = Vec::new();
    for (host, view, display_names) in inboxes {
        viewers.insert(host, ReviewViewerJson::new(&view.viewer, display_names));
        display_names_by_host.insert(host, display_names);
        for group in &view.repositories {
            pull_requests.extend(group.rows.iter().map(|row| HostedRow {
                host,
                request: ReviewPullRequestJson::from_row(group, row),
            }));
        }
    }
    let result = serde_json::json!({
        "command": "review",
        "version": 2,
        "viewers": viewers,
        "displayNamesByHost": display_names_by_host,
        "pullRequests": pull_requests,
        "hostErrors": errors,
    });
    format!(
        "{}\n",
        serde_json::to_string_pretty(&result).expect("review JSON serializes")
    )
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewRequestsJson {
    command: &'static str,
    version: u8,
    viewer: ReviewViewerJson,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    display_names: BTreeMap<String, String>,
    pull_requests: Vec<ReviewPullRequestJson>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewViewerJson {
    login: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

impl ReviewViewerJson {
    fn new(login: &str, display_names: &BTreeMap<String, String>) -> Self {
        Self {
            login: login.to_owned(),
            display_name: display_names.get(login).cloned(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewPullRequestJson {
    repository: String,
    repository_owner: String,
    repository_name: String,
    repository_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_root: Option<String>,
    external: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    review_wait_threshold_seconds: Option<u64>,
    number: u64,
    url: String,
    title: String,
    branch: String,
    base_branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    draft: bool,
    merged: bool,
    closed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    merged_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    closed_at: Option<String>,
    check_status: &'static str,
    merge_status: &'static str,
    review_status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    auto_merge_status: Option<&'static str>,
    request_state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    viewer_review_signal: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lag_since_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dismissal: Option<ReviewDismissalJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labels: Vec<ReviewLabelJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    requested_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    requested_teams: Vec<String>,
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
    reviewer_responses: Vec<ReviewResponseJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reviewer_mentions: Vec<ReviewMentionJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    dismissed_users: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    review_activity: Vec<ReviewActivityJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    timeline_events: Vec<ReviewTimelineEventJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_commit_oid: Option<String>,
}

impl ReviewPullRequestJson {
    fn from_row(repository: &ReviewRequestRepositoryView, row: &ReviewRequestRowView) -> Self {
        let status = &row.status;
        Self {
            repository: repository.repository.slug.clone(),
            repository_owner: repository
                .repository
                .slug
                .rsplit_once('/')
                .map_or("", |(owner, _)| owner)
                .to_owned(),
            repository_name: repository
                .repository
                .slug
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned(),
            repository_url: repository.repository.https_url(),
            key: repository.layout_key.clone(),
            root: repository
                .root
                .as_ref()
                .map(|root| root.display().to_string()),
            display_root: repository.display_root.clone(),
            external: repository.external,
            review_wait_threshold_seconds: repository.review_wait_threshold_seconds,
            number: status.number,
            url: review_request_url(&repository.repository, status),
            title: status.title.clone(),
            branch: status.head_branch.clone(),
            base_branch: status.base_branch.clone(),
            created_at: status.created_at.clone(),
            author: status.author.clone(),
            draft: status.draft,
            merged: status.merged,
            closed: status.closed,
            merged_at: status.merged_at.clone(),
            closed_at: status.closed_at.clone(),
            check_status: status.check_status.label(),
            merge_status: status.merge_status.label(),
            review_status: status.review_status.label(),
            auto_merge_status: review_auto_merge_status_label(status),
            request_state: row.state.label(),
            viewer_review_signal: row.viewer_signal.label(),
            lag_since_unix: row.lag_since_unix,
            dismissal: row.dismissal.as_ref().map(ReviewDismissalJson::from),
            labels: status.labels.iter().map(ReviewLabelJson::from).collect(),
            requested_users: status.requested_reviewers.users.clone(),
            requested_teams: status.requested_reviewers.teams.clone(),
            suggested_users: status.suggested_reviewers.clone(),
            approved_users: status.approved_reviewers.clone(),
            changes_requested_users: status.changes_requested_reviewers.clone(),
            commented_users: status.commented_reviewers.clone(),
            addressed_users: status.addressed_reviewers.clone(),
            reviewer_responses: status
                .reviewer_responses
                .iter()
                .map(ReviewResponseJson::from)
                .collect(),
            reviewer_mentions: status
                .reviewer_mentions
                .iter()
                .map(ReviewMentionJson::from)
                .collect(),
            dismissed_users: status.dismissed_reviewers.clone(),
            review_activity: status
                .review_activity
                .iter()
                .map(ReviewActivityJson::from)
                .collect(),
            timeline_events: status
                .timeline_events
                .iter()
                .map(ReviewTimelineEventJson::from)
                .collect(),
            latest_commit_oid: status.latest_commit_oid.clone(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDismissalJson {
    source: String,
    reason: String,
}

impl From<&ReviewRequestDismissalView> for ReviewDismissalJson {
    fn from(dismissal: &ReviewRequestDismissalView) -> Self {
        Self {
            source: dismissal.source.clone(),
            reason: dismissal.reason.clone(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewLabelJson {
    name: String,
    color: String,
}

impl From<&PullRequestLabel> for ReviewLabelJson {
    fn from(label: &PullRequestLabel) -> Self {
        Self {
            name: label.name.clone(),
            color: label.color.clone(),
        }
    }
}

fn review_auto_merge_status_label(status: &PullRequestStatusRecord) -> Option<&'static str> {
    (!status.auto_merge_status.is_not_configured()).then(|| status.auto_merge_status.label())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewActivityJson {
    reviewer: String,
    reviewed_at: String,
}

impl From<&PullRequestReviewActivity> for ReviewActivityJson {
    fn from(activity: &PullRequestReviewActivity) -> Self {
        Self {
            reviewer: activity.reviewer.clone(),
            reviewed_at: activity.reviewed_at.clone(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewResponseJson {
    reviewer: String,
    responded_at: String,
}

impl From<&PullRequestReviewerResponse> for ReviewResponseJson {
    fn from(response: &PullRequestReviewerResponse) -> Self {
        Self {
            reviewer: response.reviewer.clone(),
            responded_at: response.responded_at.clone(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewMentionJson {
    reviewer: String,
    mentioned_at: String,
}

impl From<&PullRequestReviewerMention> for ReviewMentionJson {
    fn from(mention: &PullRequestReviewerMention) -> Self {
        Self {
            reviewer: mention.reviewer.clone(),
            mentioned_at: mention.mentioned_at.clone(),
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewTimelineEventJson {
    kind: &'static str,
    created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reviewer: Option<String>,
}

impl From<&PullRequestTimelineEvent> for ReviewTimelineEventJson {
    fn from(event: &PullRequestTimelineEvent) -> Self {
        Self {
            kind: review_timeline_event_kind_label(event.kind),
            created_at: event.created_at.clone(),
            reviewer: event.reviewer.clone(),
        }
    }
}

fn review_timeline_event_kind_label(kind: PullRequestTimelineEventKind) -> &'static str {
    match kind {
        PullRequestTimelineEventKind::ReadyForReview => "ready_for_review",
        PullRequestTimelineEventKind::ConvertToDraft => "convert_to_draft",
        PullRequestTimelineEventKind::ReviewRequested => "review_requested",
    }
}

pub(in crate::commands) fn review_request_url(
    repository: &RequestRepository,
    status: &PullRequestStatusRecord,
) -> String {
    status
        .url
        .as_deref()
        .map(str::to_owned)
        .unwrap_or_else(|| repository.request_url(status.number))
}

fn review_repository_header(repository: &ReviewRequestRepositoryView, color: bool) -> String {
    let slug = &repository.repository.slug;
    let label = repository.layout_key.as_deref().unwrap_or(slug);
    let label = if repository.repository.host == "github.com" {
        label.to_owned()
    } else {
        format!("{label} ({})", repository.repository.host)
    };
    let link = osc8_link(&repository.repository.https_url(), &label);
    let suffix = repository
        .display_root
        .as_ref()
        .map(|root| format!("  {root}"))
        .unwrap_or_default();
    if color {
        format!("\x1b[1m{link}{RESET_STYLE}{suffix}")
    } else {
        format!("{label}{suffix}")
    }
}

fn review_request_row(
    repository: &ReviewRequestRepositoryView,
    row: &ReviewRequestRowView,
    viewer: &str,
    color: bool,
    terminal_width: Option<usize>,
    layout: PullRequestTableLayout,
    display_names: &BTreeMap<String, String>,
) -> String {
    let row_style = review_request_row_style(row, color);
    let pr = review_request_pr_cell(&repository.repository, &row.status, color, row_style);
    let check = pull_request_check_cell(Some(&row.status), color, row_style);
    let (state, lag) = review_request_status_cells(
        row,
        viewer,
        repository.review_wait_threshold_seconds,
        color,
        row_style,
        chrono::Utc::now(),
    );
    let title = review_request_title(row, color, layout, display_names);
    let pr_padding = " "
        .repeat(PULL_REQUEST_STATUS_PR_WIDTH.saturating_sub(row.status.number.to_string().len()));
    let prefix = format!(
        "  {pr}{pr_padding} {check} {state} {lag} ",
        pr = pr,
        pr_padding = pr_padding,
        check = check,
        state = state,
        lag = lag,
    );
    let line = match layout {
        PullRequestTableLayout::Flow => ellipsize_rendered_line(
            &flow_table_row(&prefix, &title.title, &title.suffix, &title.right),
            terminal_width,
        ),
        PullRequestTableLayout::FitTerminal => render_elastic_table_row(
            &prefix,
            &title.title,
            &title.suffix,
            &title.right,
            terminal_width,
        ),
    };
    if row_style.is_empty() {
        line
    } else {
        format!("{row_style}{line}{RESET_STYLE}")
    }
}

/// Renders an unclaimed MR against the pickup target instead of the assigned-review threshold.
fn review_request_status_cells(
    row: &ReviewRequestRowView,
    viewer: &str,
    assigned_threshold_seconds: Option<u64>,
    color: bool,
    row_style: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> (String, String) {
    let timestamp = review_request_lag_timestamp(row, viewer);
    let (state, lag) = if row.viewer_signal == ReviewRequestViewerSignal::Unclaimed {
        unclaimed_review_cells(timestamp, color, row_style, now)
    } else {
        (
            pull_request_review_cell(Some(&row.status), color, row_style),
            review_lag_cell_at(timestamp, assigned_threshold_seconds, now),
        )
    };
    let lag = render_review_lag_cell(
        &lag,
        REVIEW_LAG_WIDTH,
        color && !review_request_is_on_ice(&row.status),
        row_style,
        row.status.draft || row.status.closed || row.status.merged,
    );
    (state, lag)
}

/// Fits the pickup signal in three columns, using the same deadline for the state and the lag.
fn unclaimed_review_cells(
    created_at: Option<chrono::DateTime<chrono::Utc>>,
    color: bool,
    row_style: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> (String, ReviewLagCell) {
    let lag = review_lag_cell_at(created_at, Some(UNCLAIMED_PICKUP_THRESHOLD_SECONDS), now);
    let state = if color {
        let inverse = if lag.over_threshold { "\x1b[7m" } else { "" };
        format!("{BOLD_STYLE}{inverse}Unc{RESET_STYLE}{row_style}")
    } else if lag.over_threshold {
        "Un!".to_owned()
    } else {
        "Unc".to_owned()
    };
    (state, lag)
}

/// Returns the timestamp used to display how long a review has been waiting.
pub(in crate::commands) fn review_request_lag_timestamp(
    row: &ReviewRequestRowView,
    viewer: &str,
) -> Option<chrono::DateTime<chrono::Utc>> {
    match row.lag_since_unix {
        Some(timestamp) => chrono::DateTime::from_timestamp(timestamp, 0),
        None if row.viewer_signal == ReviewRequestViewerSignal::Unclaimed => None,
        None => viewer_review_lag_timestamp(
            &row.status,
            viewer,
            review_request_state_waits_on_viewer(row.state),
        ),
    }
}

fn review_request_row_style(row: &ReviewRequestRowView, color: bool) -> &'static str {
    if !color {
        ""
    } else if review_request_is_on_ice(&row.status) {
        PASTEL_BLUE_STYLE
    } else if row.status.draft {
        DRAFT_ROW_STYLE
    } else {
        ""
    }
}

fn review_request_is_on_ice(status: &PullRequestStatusRecord) -> bool {
    status.closed && !status.merged
}

/// Links the PR number while sharing mergeability styling with stack status.
fn review_request_pr_cell(
    repository: &RequestRepository,
    status: &PullRequestStatusRecord,
    color: bool,
    restore_style: &str,
) -> String {
    let label = pull_request_mergeability_label(
        &status.number.to_string(),
        Some(status),
        color,
        restore_style,
    );
    let url = review_request_url(repository, status);
    if color {
        osc8_link(&url, &label)
    } else {
        label
    }
}

fn review_request_state_waits_on_viewer(state: ReviewRequestState) -> bool {
    matches!(
        state,
        ReviewRequestState::New | ReviewRequestState::Answered | ReviewRequestState::Again
    )
}

fn review_request_label_chips(row: &ReviewRequestRowView, color: bool) -> Vec<String> {
    let mut labels = Vec::new();
    if let Some(dismissal) = &row.dismissal {
        labels.push(PullRequestLabel {
            name: format!("jx:dismissed:{}", dismissal.reason),
            color: JX_DISMISSAL_LABEL_COLOR.to_owned(),
        });
    }
    labels.extend(row.status.labels.iter().cloned());
    pull_request_label_chips(&labels, color, row.status.draft)
}

struct ReviewRequestTitleParts {
    title: String,
    suffix: String,
    right: String,
}

fn review_request_title(
    row: &ReviewRequestRowView,
    color: bool,
    layout: PullRequestTableLayout,
    display_names: &BTreeMap<String, String>,
) -> ReviewRequestTitleParts {
    let status = &row.status;
    let title = match layout {
        PullRequestTableLayout::Flow => ellipsize_pull_request_title(&status.title),
        PullRequestTableLayout::FitTerminal => status.title.clone(),
    };
    let title = pull_request_node_title_with_restore(Some(status), status.draft, &title, color, "");
    if review_request_is_on_ice(status) {
        return ReviewRequestTitleParts {
            title,
            suffix: String::new(),
            right: String::new(),
        };
    }
    let label_chips = review_request_label_chips(row, color);
    let author = status.author.as_deref().unwrap_or_default().trim();
    ReviewRequestTitleParts {
        title,
        suffix: label_chips.join(pull_request_label_separator(color)),
        right: render_request_author_token(
            author,
            display_names.get(author).map(String::as_str),
            color && !status.draft,
        ),
    }
}

#[cfg(test)]
#[path = "tests/review.rs"]
mod tests;
