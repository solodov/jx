use super::*;

impl From<PullRequestStackStatusReport> for StackStatusReport {
    fn from(report: PullRequestStackStatusReport) -> Self {
        let repository = report.repository.github_slug.clone();
        let url = report.repository.github_url.clone();
        let github = repository
            .split_once('/')
            .map(|(owner, name)| GitHubRepository {
                owner: owner.to_owned(),
                name: name.to_owned(),
            });
        let rows = report
            .snapshot
            .nodes
            .iter()
            .map(|node| {
                let status = node
                    .pull_request_number()
                    .and_then(|number| report.statuses.get(&number));
                let mut row = github_health(status);
                row.lifecycle = status.map_or_else(
                    || {
                        if node.merged {
                            RequestLifecycle::Merged
                        } else if node.draft {
                            RequestLifecycle::Draft
                        } else {
                            RequestLifecycle::Unknown
                        }
                    },
                    github_lifecycle,
                );
                row.title = status
                    .map(|status| status.title.trim())
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| node.display_title())
                    .to_owned();
                row.branch.clone_from(&node.branch);
                row.parent_branch.clone_from(&node.parent_branch);
                row.request = node.pull_request_number().map(|number| {
                    let target_branch = status
                        .map(|status| status.base_branch.clone())
                        .unwrap_or_else(|| node.base_branch.clone());
                    let pr_url = status
                        .and_then(|status| status.url.clone())
                        .or_else(|| {
                            node.pull_request
                                .as_ref()
                                .and_then(|request| request.url.clone())
                        })
                        .unwrap_or_else(|| format!("{url}/pull/{number}"));
                    let action_context = github.clone().map(|repository| PrActionContext {
                        repository,
                        repository_root: None,
                        pr_number: number,
                        pr_url: pr_url.clone(),
                        title: status
                            .map(|status| status.title.clone())
                            .unwrap_or_else(|| node.title.clone()),
                        branch: status
                            .map(|status| status.head_branch.clone())
                            .unwrap_or_else(|| node.branch.clone()),
                        base_branch: target_branch.clone(),
                        head_oid: status.and_then(|status| status.latest_commit_oid.clone()),
                        local_change_id: None,
                        local_commit_id: None,
                    });
                    StackRequestLink {
                        number,
                        url: pr_url,
                        target_branch,
                        action_context,
                        same_repository: true,
                        source_statuses: OpenRequestStatusLabels::default(),
                    }
                });
                row
            })
            .collect();
        Self {
            kind: RequestKind::Pull,
            repository,
            url,
            trunk: report.trunk.clone(),
            rows: order_rows(rows),
            wait_threshold_seconds: report.review_wait_threshold_seconds,
            local_context: true,
            legacy: LegacyStackStatus::GitHub(Box::new(report)),
        }
    }
}

impl StackStatusRow {
    /// Normalizes an open GitHub request with the same health facts used for personal stacks.
    pub(in crate::commands) fn github_open(
        request: PullRequestRecord,
        status: Option<&PullRequestStatusRecord>,
        author: Option<String>,
        same_repository: bool,
        repository_url: &str,
    ) -> Self {
        let mut row = github_health(status);
        row.lifecycle = status.map_or(
            if request.draft {
                RequestLifecycle::Draft
            } else {
                RequestLifecycle::Open
            },
            github_lifecycle,
        );
        row.title = status
            .map(|status| status.title.trim())
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .unwrap_or(request.title);
        row.branch = request.head_branch;
        if row.author.is_none() {
            row.author = author.map(github_person);
        }
        let target_branch = status
            .map(|status| status.base_branch.clone())
            .unwrap_or(request.base_branch);
        row.parent_branch = Some(target_branch.clone());
        row.request = Some(StackRequestLink {
            number: request.number,
            url: request
                .html_url
                .unwrap_or_else(|| format!("{repository_url}/pull/{}", request.number)),
            target_branch,
            same_repository,
            action_context: None,
            source_statuses: OpenRequestStatusLabels {
                check: status.map(|status| status.check_status.label().to_owned()),
                review: status.map(|status| status.review_status.label().to_owned()),
                merge: status.map(|status| status.merge_status.label().to_owned()),
            },
        });
        row
    }
}

fn github_lifecycle(status: &PullRequestStatusRecord) -> RequestLifecycle {
    if status.merged {
        RequestLifecycle::Merged
    } else if status.closed {
        RequestLifecycle::Closed
    } else if status.draft {
        RequestLifecycle::Draft
    } else {
        RequestLifecycle::Open
    }
}

fn github_health(status: Option<&PullRequestStatusRecord>) -> StackStatusRow {
    let Some(status) = status else {
        return StackStatusRow::default();
    };
    let reviewers = if status.merged {
        pull_request_completed_reviewers(status)
    } else if status.closed {
        Vec::new()
    } else {
        pull_request_reviewers(status)
    };
    StackStatusRow {
        check: Some(status.check_status),
        review: pull_request_review_state(status),
        mergeability: Some(status.merge_status),
        auto_merge: status.auto_merge_status,
        labels: status.labels.clone(),
        author: status.author.clone().map(github_person),
        reviewers: reviewers
            .into_iter()
            .map(|(login, state)| StackReviewer {
                person: github_person(login),
                state,
            })
            .collect(),
        wait_since: stack_review_lag_timestamp(status),
        ..StackStatusRow::default()
    }
}

fn github_person(login: String) -> StackPerson {
    StackPerson {
        login,
        display_name: None,
    }
}

/// Selects requested reviewers and review participants, never suggestion-only users.
pub(in crate::commands) fn pull_request_reviewers(
    status: &PullRequestStatusRecord,
) -> Vec<(String, ReviewerTokenState)> {
    let approved = status
        .approved_reviewers
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let changes_requested = status
        .changes_requested_reviewers
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let commented = status
        .commented_reviewers
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let addressed = status
        .addressed_reviewers
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    let requested_names = requested_reviewer_names(&status.requested_reviewers);
    let requested = requested_names.iter().cloned().collect::<BTreeSet<_>>();

    let mut tokens = Vec::new();
    for name in &requested_names {
        if approved.contains(name.as_str()) {
            continue;
        }
        let state = if changes_requested.contains(name.as_str()) {
            ReviewerTokenState::ChangesRequested
        } else if commented.contains(name.as_str()) {
            ReviewerTokenState::Commented
        } else if addressed.contains(name.as_str()) {
            ReviewerTokenState::Addressed
        } else {
            ReviewerTokenState::Requested
        };
        tokens.push((name.clone(), state));
    }
    tokens.extend(
        status
            .changes_requested_reviewers
            .iter()
            .filter(|name| !approved.contains(name.as_str()) && !requested.contains(name.as_str()))
            .map(|name| (name.to_owned(), ReviewerTokenState::ChangesRequested)),
    );
    tokens.extend(
        status
            .commented_reviewers
            .iter()
            .filter(|name| {
                !approved.contains(name.as_str())
                    && !changes_requested.contains(name.as_str())
                    && !requested.contains(name.as_str())
            })
            .map(|name| (name.to_owned(), ReviewerTokenState::Commented)),
    );
    tokens.extend(
        status
            .addressed_reviewers
            .iter()
            .filter(|name| {
                !approved.contains(name.as_str())
                    && !changes_requested.contains(name.as_str())
                    && !commented.contains(name.as_str())
                    && !requested.contains(name.as_str())
            })
            .map(|name| (name.to_owned(), ReviewerTokenState::Addressed)),
    );
    // Dismissed reviews are stale reviewer context, not an active GitHub request.
    tokens.extend(
        status
            .dismissed_reviewers
            .iter()
            .filter(|name| {
                !approved.contains(name.as_str())
                    && !changes_requested.contains(name.as_str())
                    && !commented.contains(name.as_str())
                    && !addressed.contains(name.as_str())
                    && !requested.contains(name.as_str())
            })
            .map(|name| (name.to_owned(), ReviewerTokenState::Addressed)),
    );
    tokens.extend(status.approved_reviewers.iter().map(|name| {
        let state = if commented.contains(name.as_str()) {
            ReviewerTokenState::ApprovedWithComments
        } else {
            ReviewerTokenState::Approved
        };
        (name.to_owned(), state)
    }));
    tokens
}

pub(in crate::commands) fn pull_request_completed_reviewers(
    status: &PullRequestStatusRecord,
) -> Vec<(String, ReviewerTokenState)> {
    let approved = status
        .approved_reviewers
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();

    let changes_requested = status
        .changes_requested_reviewers
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();

    let mut tokens = Vec::new();
    tokens.extend(
        status
            .changes_requested_reviewers
            .iter()
            .filter(|name| !approved.contains(name.as_str()))
            .map(|name| (name.to_owned(), ReviewerTokenState::ChangesRequested)),
    );
    tokens.extend(
        status
            .commented_reviewers
            .iter()
            .filter(|name| {
                !approved.contains(name.as_str()) && !changes_requested.contains(name.as_str())
            })
            .map(|name| (name.to_owned(), ReviewerTokenState::Commented)),
    );
    tokens.extend(
        status
            .approved_reviewers
            .iter()
            .map(|name| (name.to_owned(), ReviewerTokenState::MergedApproved)),
    );
    tokens
}

fn requested_reviewer_names(reviewers: &ReviewerSelection) -> Vec<String> {
    let mut names = reviewers.users.clone();
    names.extend(reviewers.teams.iter().map(|team| format!("team/{team}")));
    names
}

/// Gives change requests priority, then distinguishes partial approval from completed review.
pub(in crate::commands) fn pull_request_review_state(
    status: &PullRequestStatusRecord,
) -> Option<RequestReviewState> {
    if !pull_request_has_reviewers(status) {
        return None;
    }
    if status.review_status == PullRequestReviewStatus::ChangesRequested
        || !status.changes_requested_reviewers.is_empty()
    {
        return Some(RequestReviewState::ChangesRequested);
    }
    if !status.approved_reviewers.is_empty() {
        return Some(
            if status.review_status == PullRequestReviewStatus::Approved
                && status.commented_reviewers.is_empty()
            {
                RequestReviewState::Approved
            } else {
                RequestReviewState::Partial
            },
        );
    }
    if !status.commented_reviewers.is_empty() {
        return Some(RequestReviewState::Commented);
    }
    if !status.requested_reviewers.is_empty()
        || matches!(
            status.review_status,
            PullRequestReviewStatus::ReviewRequired | PullRequestReviewStatus::ReviewRequested
        )
    {
        return Some(RequestReviewState::Waiting);
    }
    None
}

/// Counts requested users/teams and past review participants, but never suggested reviewers.
pub(in crate::commands) fn pull_request_has_reviewers(status: &PullRequestStatusRecord) -> bool {
    !status.requested_reviewers.is_empty()
        || !status.approved_reviewers.is_empty()
        || !status.changes_requested_reviewers.is_empty()
        || !status.commented_reviewers.is_empty()
        || !status.addressed_reviewers.is_empty()
        || !status.dismissed_reviewers.is_empty()
        || !status.review_activity.is_empty()
}
