use super::*;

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
    requests: Option<Vec<OpenStackRequestJson>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl From<&GlobalStackStatusEntry> for StackStatusRepositoryJson {
    fn from(entry: &GlobalStackStatusEntry) -> Self {
        let report = entry.result.as_ref().ok();
        let mut json = Self {
            key: entry.key.clone(),
            root: entry.root.display().to_string(),
            repository: report
                .map(|report| report.repository.slug.clone())
                .or_else(|| entry.repository.as_ref().map(GitHubRepository::slug)),
            url: report
                .map(|report| report.repository.https_url())
                .or_else(|| entry.repository.as_ref().map(GitHubRepository::https_url)),
            trunk: report
                .and_then(|report| report.trunk.as_ref())
                .map(StackStatusTrunkJson::from),
            pull_requests: Vec::new(),
            provider: None,
            merge_requests: Vec::new(),
            requests: None,
            error: entry.result.as_ref().err().cloned(),
        };
        if let Some(report) = report {
            match &report.legacy {
                LegacyStackStatus::GitHub(report) => {
                    json.pull_requests = stack_status_pull_requests_json(report)
                }
                LegacyStackStatus::GitLab(report) => {
                    json.provider = Some("gitlab");
                    json.merge_requests = report.rows.clone();
                }
                LegacyStackStatus::OpenRequests => {
                    json.provider = Some(match report.kind {
                        RequestKind::Pull => "github",
                        RequestKind::Merge => "gitlab",
                    });
                    json.requests = Some(
                        report
                            .rows
                            .iter()
                            .filter_map(OpenStackRequestJson::from_row)
                            .collect(),
                    );
                }
            }
        }
        json
    }
}

/// Version 1 fields for the all-author listing. These are not the row model used by the UI.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenStackRequestJson {
    number: u64,
    title: String,
    author: Option<String>,
    branch: String,
    target_branch: String,
    url: String,
    same_repository: bool,
    draft: bool,
    check_status: Option<String>,
    review_status: Option<String>,
    merge_status: Option<String>,
    parent: Option<u64>,
    depth: usize,
}

impl OpenStackRequestJson {
    fn from_row(row: &domain::OrderedStackRequest<StackStatusRow>) -> Option<Self> {
        let value = &row.value;
        let request = value.request.as_ref()?;
        Some(Self {
            number: request.number,
            title: value.title.clone(),
            author: value.author.as_ref().map(|author| author.login.clone()),
            branch: value.branch.clone(),
            target_branch: request.target_branch.clone(),
            url: request.url.clone(),
            same_repository: request.same_repository,
            draft: value.lifecycle == RequestLifecycle::Draft,
            check_status: request.source_statuses.check.clone(),
            review_status: request.source_statuses.review.clone(),
            merge_status: request.source_statuses.merge.clone(),
            parent: row.parent,
            depth: row.depth,
        })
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
            github_url: trunk.repository.https_url(),
            local_trunk_sha: trunk.local_trunk_sha.clone(),
            local_trunk_short_sha: trunk.local_trunk_short_sha.clone(),
            local_ahead_by: trunk.local_ahead_by,
            state: trunk.comparison.github_label(),
            github_ahead_by: trunk.comparison.remote_ahead_by,
            github_behind_by: trunk.comparison.remote_behind_by,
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
    report
        .snapshot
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
