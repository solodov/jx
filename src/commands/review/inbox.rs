use super::*;
use crate::gitlab::{is_review_project_slug, GitLabReviewInbox};
use crate::repository::{pull_request_store_file, RepoReviewConfig, GITLAB_COM};
use sha2::{Digest, Sha256};

mod gitlab_actions;
mod gitlab_cache;
mod gitlab_dismissals;

pub(super) use gitlab_actions::{dismiss_gitlab_review, gitlab_selector, undismiss_gitlab_review};
use gitlab_cache::{GitLabInboxCache, GitLabInboxSnapshot};
use gitlab_dismissals::GitLabDismissals;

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
    if request.format == ReviewFormat::Json {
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
            Err(CommandError::Workflow(error))
                if !gitlab_enabled
                    && !request.cached
                    && matches!(
                        *error,
                        WorkflowError::GitHub(crate::github::GitHubError::MissingToken)
                    ) =>
            {
                return Err(CommandError::Check {
                    message: "No review credentials found. Set JX_GITLAB_TOKEN for GitLab.com, or set JX_GITHUB_TOKEN, GH_TOKEN, GITHUB_TOKEN, or configure [auth.keychain] for GitHub.".to_owned(),
                });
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
            &config,
            services,
            progress,
            span,
            &gitlab_token,
        )
        .and_then(|(snapshot, warning)| {
            let reconcile = cleanup == ReviewCleanupMode::Record
                && warning.is_none()
                && !(request.cached && previous_errors.contains_key(GITLAB_COM));
            let visibility = GitLabInboxVisibility {
                mode,
                dismissed: load_gitlab_dismissals(environment, &snapshot, reconcile)?,
            };
            Ok((
                gitlab_review_view(
                    environment,
                    &config,
                    &request.repo_filters,
                    snapshot.inbox,
                    visibility,
                )?,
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
    config: &WorkflowConfig,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    span: &mut PerfSpan,
    token: &TokenSource,
) -> Result<(GitLabInboxSnapshot, Option<String>), CommandError> {
    let cache = GitLabInboxCache::for_token(environment, token)?;
    if cached {
        return cache.read()?.map(|inbox| (inbox, None)).ok_or_else(|| CommandError::Check {
            message: "no cached GitLab review inbox is available for this token; run `jx review` first".to_owned(),
        });
    }

    progress.status("Loading GitLab review requests…");
    let unassigned_projects = gitlab_unassigned_projects(config, environment)?;
    let started_at = chrono::Utc::now().timestamp_micros();
    match span.measure(
        "review.gitlab.fetch",
        [perf_attr(
            "unassigned_project_count",
            unassigned_projects.len(),
        )],
        || services.gitlab_review_inbox(&unassigned_projects),
    ) {
        Ok(inbox) => {
            let snapshot = GitLabInboxSnapshot::new(started_at, inbox);
            let warning = cache
                .write(&snapshot)
                .err()
                .map(|error| format!("could not save the live inbox: {error}"));
            Ok((snapshot, warning))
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
            let (&host, loaded) = self.hosts.iter().next().expect("one inbox");
            if host == GITLAB_COM && loaded.view.repositories.is_empty() {
                let mut frame = PullRequestTableFrame::default();
                frame.push_line("GitLab.com: no matching reviews.");
                return frame;
            }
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

/// Finds opted-in GitLab projects without enumerating all projects the account can access.
fn gitlab_unassigned_projects(
    config: &WorkflowConfig,
    environment: &RuntimeEnvironment,
) -> Result<Vec<String>, CommandError> {
    let enables_unassigned = |policy: &RepoReviewConfig| policy.include_unassigned == Some(true);
    let rules = config
        .repo
        .rules
        .iter()
        .filter(|rule| enables_unassigned(&rule.policy.review));
    if !enables_unassigned(&config.repo.base.review) && rules.clone().next().is_none() {
        return Ok(Vec::new());
    }
    // Exact rules can name projects outside the local layout. Globs match known checkouts only.
    let mut projects: BTreeSet<_> = rules
        .filter(|rule| is_review_project_slug(&rule.repo))
        .map(|rule| rule.repo.clone())
        .collect();
    projects.extend(
        global_work_repositories(config, environment)?
            .into_iter()
            .map(|checkout| checkout.request_repository())
            .filter(|repository| repository.host == GITLAB_COM)
            .map(|repository| repository.slug),
    );
    if let Some(repository) = LocalRepositoryContext::discover(environment)
        .ok()
        .and_then(|local| {
            local
                .resolved_origin()
                .ok()
                .flatten()
                .map(|origin| RequestRepository::from(&origin.repository))
        })
    {
        if repository.host == GITLAB_COM {
            projects.insert(repository.slug);
        }
    }
    projects.retain(|slug| enables_unassigned(&config.repo.review_for_slug(slug)));
    Ok(projects.into_iter().collect())
}

struct GitLabInboxVisibility {
    mode: ReviewDismissalMode,
    dismissed: BTreeSet<(String, u64)>,
}

/// Retires dismissals when a complete refresh sees new attention or the request leaves the inbox.
fn load_gitlab_dismissals(
    environment: &RuntimeEnvironment,
    snapshot: &GitLabInboxSnapshot,
    reconcile: bool,
) -> Result<BTreeSet<(String, u64)>, CommandError> {
    let inbox = &snapshot.inbox;
    let mut hidden = BTreeSet::new();
    if let Some(dismissals) = GitLabDismissals::open(environment, inbox.viewer.id, false)? {
        let incoming = inbox
            .requests
            .iter()
            .map(|request| {
                (
                    (request.repository.slug.as_str(), request.status.number),
                    request,
                )
            })
            .collect::<BTreeMap<_, _>>();
        for dismissal in dismissals.all()? {
            if incoming
                .get(&(dismissal.project.as_str(), dismissal.iid))
                .is_some_and(|request| dismissal.matches(request))
            {
                hidden.insert((dismissal.project, dismissal.iid));
            } else if reconcile && snapshot.started_at_us > dismissal.changed_at_us {
                dismissals.remove(&dismissal)?;
            }
        }
    }
    Ok(hidden)
}

fn gitlab_review_view(
    environment: &RuntimeEnvironment,
    config: &WorkflowConfig,
    filters: &[String],
    inbox: GitLabReviewInbox,
    visibility: GitLabInboxVisibility,
) -> Result<LoadedReviewRequestsView, CommandError> {
    let filters = review_filter_matchers(filters)?;
    let layouts = gitlab_review_checkouts(&inbox, config, environment)?;
    let mut display_names = BTreeMap::new();
    if let Some(name) = inbox.viewer.name {
        display_names.insert(inbox.viewer.username.clone(), name);
    }
    let mut repositories = BTreeMap::new();
    for entry in inbox.requests {
        let dismissed = visibility
            .dismissed
            .contains(&(entry.repository.slug.clone(), entry.status.number));
        if (visibility.mode == ReviewDismissalMode::Apply && dismissed)
            || (visibility.mode == ReviewDismissalMode::Only && !dismissed)
        {
            continue;
        }
        let layout = layouts.get(&entry.repository.slug);
        let project_name = entry.repository.slug.rsplit('/').next().unwrap_or_default();
        let host_path = format!("{}/{}", entry.repository.host, entry.repository.slug);
        let url = entry.repository.https_url();
        let mut labels = vec![
            entry.repository.slug.as_str(),
            project_name,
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
        if entry.unclaimed && review_policy.include_unassigned != Some(true) {
            continue;
        }
        let mut status = entry.status;
        if visibility.mode == ReviewDismissalMode::Apply
            && review_policy.hide_pending_checks.unwrap_or(false)
            && status.check_status == PullRequestCheckStatus::Pending
        {
            continue;
        }
        status.title = stack_policy.rewrite_title(&status.title);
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
        let since = if entry.unclaimed {
            status.created_at.as_deref()
        } else {
            entry.requested_at.as_deref()
        };
        let lag_since_unix = since
            .and_then(|timestamp| chrono::DateTime::parse_from_rfc3339(timestamp).ok())
            .map(|timestamp| timestamp.timestamp());
        group.rows.push(ReviewRequestRowView {
            status,
            state: ReviewRequestState::New,
            viewer_signal: if entry.unclaimed {
                ReviewRequestViewerSignal::Unclaimed
            } else {
                ReviewRequestViewerSignal::None
            },
            lag_since_unix,
            dismissal: dismissed.then(|| ReviewRequestDismissalView {
                source: "manual".to_owned(),
                reason: "manual".to_owned(),
            }),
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

/// Exposes checkout actions only when the primary checkout still has the request's origin.
fn gitlab_review_checkouts(
    inbox: &GitLabReviewInbox,
    config: &WorkflowConfig,
    environment: &RuntimeEnvironment,
) -> Result<BTreeMap<String, WorkRepository>, CommandError> {
    let projects = inbox
        .requests
        .iter()
        .map(|request| request.repository.slug.as_str())
        .collect::<BTreeSet<_>>();
    let mut checkouts = BTreeMap::new();
    if !projects.is_empty() {
        for candidate in global_work_repositories(config, environment)? {
            let identity = candidate.request_repository();
            if identity.host != GITLAB_COM || !projects.contains(identity.slug.as_str()) {
                continue;
            }
            let checkout_environment = environment.with_current_dir(&candidate.root);
            let matches =
                LocalRepositoryContext::discover(&checkout_environment).is_ok_and(|context| {
                    context.resolved_origin().is_ok_and(|origin| {
                        origin.is_some_and(|origin| {
                            identity == RequestRepository::from(&origin.repository)
                        })
                    })
                });
            if matches {
                checkouts.insert(identity.slug, candidate);
            }
        }
    }
    Ok(checkouts)
}
