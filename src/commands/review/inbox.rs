use super::*;
use crate::gitlab::GitLabReviewInbox;
use crate::repository::{pull_request_store_file, GITLAB_COM};
use sha2::{Digest, Sha256};

mod gitlab_cache;

const GITHUB: &str = "github.com";

/// Loads each configured host without treating a failed refresh as an empty inbox.
pub(super) fn load_inboxes(
    request: &ReviewRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    span: &mut PerfSpan,
    cleanup: ReviewCleanupMode,
    previous_errors: &BTreeMap<String, String>,
) -> Result<LoadedInboxes, CommandError> {
    let mode = if request.action == ReviewAction::Dismissed {
        ReviewDismissalMode::Only
    } else {
        ReviewDismissalMode::Apply
    };
    let mut loaded = LoadedInboxes::default();
    if request.format == ReviewFormat::Json || mode != ReviewDismissalMode::Apply {
        let github = load_review_requests_view(
            request,
            environment,
            services,
            progress,
            span,
            mode,
            cleanup,
        )?;
        loaded.hosts.insert(GITHUB, github);
        return Ok(loaded);
    }

    let config = WorkflowConfig::discover_for_clone(environment)?;
    let github_token = TokenSource::discover(environment, &config);
    let gitlab_token = TokenSource::discover_gitlab(environment);
    let gitlab_enabled = gitlab_token != TokenSource::Missing;
    // With no GitLab token, keep the existing GitHub-only and offline paths intact.
    if (!gitlab_enabled || github_token != TokenSource::Missing)
        && !(request.cached && previous_errors.contains_key(GITHUB))
    {
        match load_review_requests_view(
            request,
            environment,
            services,
            progress,
            span,
            mode,
            cleanup,
        ) {
            Ok(inbox) => {
                loaded.hosts.insert(GITHUB, inbox);
            }
            Err(error) if !gitlab_enabled => return Err(error),
            Err(error) => {
                loaded.errors.insert(GITHUB.to_owned(), error.to_string());
            }
        }
    }
    if gitlab_enabled {
        let result = load_gitlab_inbox(
            request.cached,
            environment,
            services,
            progress,
            span,
            &gitlab_token,
        )
        .and_then(|(inbox, warning)| {
            Ok((
                gitlab_review_view(environment, &config, &request.repo_filters, inbox)?,
                warning,
            ))
        });
        match result {
            Ok((view, warning)) => {
                loaded.hosts.insert(GITLAB_COM, view);
                if let Some(warning) = warning {
                    loaded.errors.insert(GITLAB_COM.to_owned(), warning);
                }
            }
            Err(error) => {
                loaded
                    .errors
                    .insert(GITLAB_COM.to_owned(), error.to_string());
            }
        }
    }
    if request.cached {
        loaded.errors.extend(previous_errors.clone());
    }
    if loaded.hosts.is_empty() {
        return Err(CommandError::Check {
            message: loaded
                .errors
                .iter()
                .map(|(host, message)| format!("{host}: {message}"))
                .collect::<Vec<_>>()
                .join("\n"),
        });
    }
    Ok(loaded)
}

fn load_gitlab_inbox(
    cached: bool,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    span: &mut PerfSpan,
    token: &TokenSource,
) -> Result<(GitLabReviewInbox, Option<String>), CommandError> {
    let cache = gitlab_cache::GitLabInboxCache::for_token(environment, token)?;
    if cached {
        return cache.read()?.map(|inbox| (inbox, None)).ok_or_else(|| CommandError::Check {
            message: "no cached GitLab review inbox is available for this token; run `jx review` first".to_owned(),
        });
    }

    progress.status("Loading GitLab review requests…");
    match span.measure("review.gitlab.fetch", Vec::new(), || {
        services.gitlab_review_inbox()
    }) {
        Ok(inbox) => {
            let warning = cache
                .write(&inbox)
                .err()
                .map(|error| format!("could not save the live inbox: {error}"));
            Ok((inbox, warning))
        }
        Err(error) => match cache.read() {
            Ok(Some(inbox)) => Ok((inbox, Some(format!("{error} Showing cached results.")))),
            Ok(None) => Err(CommandError::Check {
                message: error.to_string(),
            }),
            Err(cache_error) => Err(CommandError::Check {
                message: format!("{error} Cache unavailable: {cache_error}"),
            }),
        },
    }
}

#[derive(Default)]
pub(super) struct LoadedInboxes {
    hosts: BTreeMap<&'static str, LoadedReviewRequestsView>,
    pub(super) errors: BTreeMap<String, String>,
}

impl LoadedInboxes {
    pub(super) fn render_human(
        &self,
        output: OutputMode,
        layout: PullRequestTableLayout,
    ) -> PullRequestTableFrame {
        if self.hosts.len() == 1 && self.errors.is_empty() {
            let loaded = self.hosts.values().next().expect("one inbox");
            return render_review_requests(
                &loaded.view,
                output.color,
                output.terminal_width,
                layout,
                &loaded.display_names,
            );
        }
        let mut frame = PullRequestTableFrame::default();
        for (host, error) in &self.errors {
            frame.push_line(&format!(
                "{host}: {}",
                error.split_whitespace().collect::<Vec<_>>().join(" ")
            ));
        }
        for loaded in self.hosts.values() {
            append_review_requests(
                &mut frame,
                &loaded.view,
                output.color,
                output.terminal_width,
                layout,
                &loaded.display_names,
            );
        }
        frame
    }

    pub(super) fn render_legacy_json(&self) -> String {
        let github = &self.hosts[GITHUB];
        render_review_requests_json(&github.view, &github.display_names)
    }

    pub(super) fn render_json(&self) -> String {
        render_review_requests_json_v2(
            self.hosts
                .iter()
                .map(|(&host, loaded)| (host, &loaded.view, &loaded.display_names)),
            &self.errors,
        )
    }
}

fn gitlab_review_view(
    environment: &RuntimeEnvironment,
    config: &WorkflowConfig,
    filters: &[String],
    inbox: GitLabReviewInbox,
) -> Result<LoadedReviewRequestsView, CommandError> {
    let filters = review_filter_matchers(filters)?;
    let mut display_names = BTreeMap::new();
    if let Some(name) = inbox.viewer.name {
        display_names.insert(inbox.viewer.username.clone(), name);
    }
    let layouts = if inbox.requests.is_empty() {
        Vec::new()
    } else {
        global_work_repositories(config, environment)?
    };
    let mut repositories = BTreeMap::new();
    for entry in inbox.requests {
        let layout = layouts
            .iter()
            .find(|layout| layout.request_repository() == entry.repository);
        let namespace = entry.repository.slug.rsplit('/').next().unwrap_or_default();
        let host_path = format!("{}/{}", entry.repository.host, entry.repository.slug);
        let url = entry.repository.https_url();
        let mut labels = vec![
            entry.repository.slug.as_str(),
            namespace,
            host_path.as_str(),
            url.as_str(),
        ];
        if let Some(layout) = layout {
            labels.push(&layout.key);
        }
        if !review_filter_matches(labels, &filters) {
            continue;
        }
        let stack_policy = config.repo.stack_status_for_slug(&entry.repository.slug);
        let review_policy = config.repo.review_for_slug(&entry.repository.slug);
        let mut status = entry.status;
        if review_policy.hide_pending_checks.unwrap_or(false)
            && status.check_status == PullRequestCheckStatus::Pending
        {
            continue;
        }
        status = apply_review_request_status_policy(status, &stack_policy, &review_policy);
        if let (Some(login), Some(name)) = (&status.author, entry.author_name) {
            display_names.insert(login.clone(), name);
        }
        let group = repositories
            .entry(entry.repository.slug.clone())
            .or_insert_with(|| ReviewRequestRepositoryView {
                repository: entry.repository,
                layout_key: layout.map(|layout| layout.key.clone()),
                root: layout.map(|layout| layout.root.clone()),
                display_root: layout.map(|layout| display_path(&layout.root, environment)),
                rows: Vec::new(),
                external: layout.is_none(),
                review_wait_threshold_seconds: stack_policy.review_wait_threshold_seconds,
            });
        let lag_since_unix = entry
            .requested_at
            .as_deref()
            .and_then(|timestamp| chrono::DateTime::parse_from_rfc3339(timestamp).ok())
            .map(|timestamp| timestamp.timestamp());
        group.rows.push(ReviewRequestRowView {
            status,
            state: ReviewRequestState::New,
            viewer_signal: ReviewRequestViewerSignal::None,
            lag_since_unix,
            dismissal: None,
        });
    }
    let viewer = inbox.viewer.username;
    let mut repositories = repositories.into_values().collect::<Vec<_>>();
    sort_review_repositories(&mut repositories);
    for group in &mut repositories {
        group.rows.sort_by_cached_key(|row| {
            let since = review_request_lag_timestamp(row, &viewer);
            (since.is_none(), since, row.status.number)
        });
    }
    Ok(LoadedReviewRequestsView {
        view: ReviewRequestsView {
            viewer,
            repositories,
        },
        display_names,
    })
}
