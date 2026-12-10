use super::*;
use crate::gitlab::{merge_request_title_without_draft_prefix, GitLabOpenRequest, GitLabUser};

impl From<GitLabStackStatusReport> for StackStatusReport {
    fn from(report: GitLabStackStatusReport) -> Self {
        let rows = report
            .rows
            .iter()
            .map(|row| {
                let lifecycle = match row.lifecycle {
                    "open" => RequestLifecycle::Open,
                    "draft" => RequestLifecycle::Draft,
                    "merged" => RequestLifecycle::Merged,
                    "closed" | "locked" => RequestLifecycle::Closed,
                    _ => RequestLifecycle::Unknown,
                };
                let mut status = gitlab_health(
                    row.pipeline_status.as_deref(),
                    row.merge_status.as_deref(),
                    row.approvals.as_ref().and_then(|approvals| {
                        approval_state(approvals.approved, approvals.approvals_required)
                    }),
                );
                status.lifecycle = lifecycle;
                status.title.clone_from(&row.title);
                status.display_title = gitlab_display_title(&row.title, lifecycle);
                status.branch.clone_from(&row.branch);
                status.parent_branch.clone_from(&row.parent_branch);
                status.author = row.author.as_ref().map(gitlab_person);
                status.age_since = gitlab_age_since(row.created_at.as_deref());
                if matches!(lifecycle, RequestLifecycle::Open | RequestLifecycle::Draft) {
                    status.reviewers = gitlab_reviewers(
                        &row.reviewers,
                        row.approvals
                            .iter()
                            .flat_map(|approvals| &approvals.approved_by)
                            .map(|approval| &approval.user),
                    );
                }
                status.request = Some(StackRequestLink {
                    number: row.iid,
                    url: row.url.clone(),
                    target_branch: row.target_branch.clone(),
                    source_branch: row.branch.clone(),
                    head_oid: row.head_oid.clone(),
                    same_repository: true,
                    source_statuses: OpenRequestStatusLabels::default(),
                });
                status
            })
            .collect();
        Self {
            kind: RequestKind::Merge,
            repository: RequestRepository {
                host: crate::gitlab::API_HOST.to_owned(),
                slug: report.project.clone(),
            },
            rows: order_rows(rows),
            trunk: None,
            wait_threshold_seconds: None,
            scope: StackStatusScope::Mine,
            legacy: LegacyStackStatus::GitLab(report),
        }
    }
}

impl StackStatusRow {
    /// Normalizes the batched GitLab response with the same status rules as the REST adapter.
    pub(in crate::commands) fn gitlab_open(
        request: GitLabOpenRequest,
        project: &str,
        repository_url: &str,
    ) -> Self {
        let check = request
            .head_pipeline
            .map(|pipeline| pipeline.status.to_ascii_lowercase());
        let merge = request
            .detailed_merge_status
            .map(|status| status.to_ascii_lowercase());
        let review = approval_state(request.approved, request.approvals_required);
        let mut row = gitlab_health(check.as_deref(), merge.as_deref(), review);
        row.lifecycle = if request.draft {
            RequestLifecycle::Draft
        } else {
            RequestLifecycle::Open
        };
        row.display_title = gitlab_display_title(&request.title, row.lifecycle);
        row.title = request.title;
        row.branch = request.source_branch;
        row.parent_branch = Some(request.target_branch.clone());
        row.author = request.author.as_ref().map(gitlab_person);
        row.age_since = gitlab_age_since(request.created_at.as_deref());
        row.reviewers = gitlab_reviewers(
            request.reviewers.as_ref().map_or(&[], |users| &users.nodes),
            request.approved_by.iter().flat_map(|users| &users.nodes),
        );
        row.request = Some(StackRequestLink {
            number: request.iid,
            url: gitlab_pull_request_url(repository_url, request.iid),
            same_repository: request
                .source_project
                .is_some_and(|source| source.full_path == project),
            target_branch: request.target_branch,
            source_branch: row.branch.clone(),
            head_oid: request.diff_head_sha,
            source_statuses: OpenRequestStatusLabels {
                check,
                review: review.map(str::to_owned),
                merge,
            },
        });
        row
    }
}

/// Hides a redundant GitLab draft marker without changing the request title.
fn gitlab_display_title(title: &str, lifecycle: RequestLifecycle) -> Option<String> {
    if lifecycle != RequestLifecycle::Draft {
        return None;
    }
    let display_title = merge_request_title_without_draft_prefix(title);
    (display_title != title).then(|| display_title.to_owned())
}

/// Uses the MR creation date when GitLab review activity hasn't been loaded.
fn gitlab_age_since(created_at: Option<&str>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(created_at?)
        .ok()
        .map(|timestamp| timestamp.with_timezone(&Utc))
}

fn gitlab_health(check: Option<&str>, merge: Option<&str>, review: Option<&str>) -> StackStatusRow {
    StackStatusRow {
        check: match check {
            Some("success") => Some(PullRequestCheckStatus::Passing),
            Some("failed" | "canceled") => Some(PullRequestCheckStatus::Failing),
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
        },
        review: match review {
            Some("approved") => Some(RequestReviewState::Approved),
            Some("pending") => Some(RequestReviewState::Waiting),
            _ => None,
        },
        mergeability: match merge {
            Some("mergeable") => Some(PullRequestMergeStatus::Mergeable),
            Some("conflict") => Some(PullRequestMergeStatus::Conflicting),
            _ => None,
        },
        ..StackStatusRow::default()
    }
}

fn approval_state(approved: Option<bool>, required: Option<u64>) -> Option<&'static str> {
    match (approved, required) {
        (Some(true), Some(0)) => Some("not needed"),
        (Some(true), _) => Some("approved"),
        (Some(false), _) => Some("pending"),
        _ => None,
    }
}

fn gitlab_person(user: &GitLabUser) -> StackPerson {
    StackPerson {
        login: user.username.clone(),
        display_name: user.name.clone(),
    }
}

/// Lists reviewer assignments and actual approvals without guessing individual decisions.
fn gitlab_reviewers<'a>(
    requested: &[GitLabUser],
    approvers: impl Iterator<Item = &'a GitLabUser>,
) -> Vec<StackReviewer> {
    let approvers = approvers.collect::<Vec<_>>();
    let approved = approvers
        .iter()
        .map(|user| user.username.as_str())
        .collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();
    requested
        .iter()
        .filter(|user| !approved.contains(user.username.as_str()))
        .map(|user| (user, ReviewerTokenState::Requested))
        .chain(
            approvers
                .iter()
                .copied()
                .map(|user| (user, ReviewerTokenState::Approved)),
        )
        .filter(|(user, _)| seen.insert(user.username.as_str()))
        .map(|(user, state)| StackReviewer {
            person: gitlab_person(user),
            state,
        })
        .collect()
}
