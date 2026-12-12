use super::*;
use crate::jj::{StackPublishMetrics, StackPublishNodeFacts};

mod aliases;
mod dashboard_snapshot;
mod dismissals;
mod github_publish;
mod gitlab_publish;
mod local_move;
mod publish;
mod publish_confirmation;
mod publish_git;
mod readiness;
mod retirement;
mod reviewers;
mod selectors;
use publish::{
    plan_in_stack_order, CompletedPublish, PublishAdapter, PublishPlanInputs, PublishReport,
    StackPublisher,
};
use publish_confirmation::{confirm_stack_publish_plans, StackPublishPlan};
pub(super) use selectors::resolve_stack_publish_revisions;
use selectors::{readiness_selects_all, stack_readiness_by_index};

#[cfg(test)]
use crate::repository::StackMetadataNode;

/// Fits terminal output the same way in either mode and keeps piped output compact.
fn stack_status_layout(terminal_width: Option<usize>) -> PullRequestTableLayout {
    if terminal_width.is_some() {
        PullRequestTableLayout::FitTerminal
    } else {
        PullRequestTableLayout::Flow
    }
}

/// Handles repo-local pull-request stack state that survives bookmark movement.
pub(super) fn handle_stack(
    request: StackRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    prompts: &PromptHandlers<'_>,
    output: OutputMode,
) -> Result<CommandResult, CommandError> {
    let perf = PerfLog::from_environment(environment);
    if let StackRequest::Status(request) = request {
        if request.interactive {
            return run_stack_status_dashboard(request, environment);
        }
        if request.all {
            return handle_global_stack_status(
                request,
                environment,
                services,
                progress,
                output,
                &perf,
            );
        }
        return run_current_stack_status(&request, environment, services, progress, output, &perf);
    }

    if matches!(request, StackRequest::Dismissed) {
        return dismissals::list(environment);
    }
    let local = LocalRepositoryContext::discover(environment)?;
    if let StackRequest::Close(request) = request {
        return retirement::run(request, &local, environment, services);
    }
    if let StackRequest::Dismiss { url, hide } = request {
        return retirement::set_dismissed(&url, hide, &local, environment, services);
    }
    if let StackRequest::SetReadiness(request) = request {
        return readiness::set_readiness(request, local, services, progress, &perf);
    }
    if let StackRequest::Move(request) = &request {
        if request.no_sync {
            return local_move::run(&local, request, services, progress);
        }
    }
    if let StackRequest::Plan(request) = &request {
        let slug = local
            .resolved_origin()?
            .map(|origin| origin.repository.slug())
            .or_else(|| {
                workspace_identity(&local, environment)
                    .ok()
                    .map(|identity| identity.slug())
            })
            .unwrap_or_default();
        let target = GitSyncTarget::for_local(&local, slug);
        progress.status("Planning pull request stack…");
        let facts = services.stack_plan_facts(&target, &stack_plan_selection(&request.revisions));
        progress.finish();
        return Ok(CommandResult::success(render_stack_plan(&facts?)?));
    }
    if matches!(
        &request,
        StackRequest::Publish(_)
            | StackRequest::CompleteReviewers(_)
            | StackRequest::Move(_)
            | StackRequest::Show
            | StackRequest::Open { .. }
    ) {
        if let Some(origin) = local
            .resolved_origin()?
            .filter(|origin| origin.repository.provider == LayoutProvider::GitLab)
        {
            let repository = origin.repository;
            return match &request {
                StackRequest::Publish(publish) => gitlab_publish::publish(
                    StackPublisher {
                        environment,
                        services,
                        progress,
                        prompts,
                        output,
                        perf: &perf,
                        target: GitSyncTarget {
                            workspace_root: &local.workspace_root,
                            slug: repository.slug(),
                            rebase_strategy: RepoSyncRebaseStrategy::Always,
                        },
                        repository_root: &local.repository_root,
                        repository: (&repository).into(),
                        metadata_trust: StackMetadataTrust::ExtendVerified,
                    },
                    publish,
                    &local,
                    &repository,
                ),
                StackRequest::CompleteReviewers(request) => {
                    let project = repository.slug();
                    let reviewers = local.config.repo.reviewer_completion_for_slug(&project);
                    Ok(CommandResult::success(render_stack_reviewer_completion(
                        reviewers
                            .into_iter()
                            .filter(|target| matches!(target, ReviewerTarget::User { .. })),
                        &request.prefix,
                    )))
                }
                StackRequest::Move(_) => Err(CommandError::GitLabStackMoveRequiresNoSync),
                request @ (StackRequest::Show | StackRequest::Open { .. }) => {
                    if !repository.supports_gitlab_api() {
                        return Err(RepositoryError::GitLabWorkflowUnsupported.into());
                    }
                    let repository = RequestRepository::from(&repository);
                    let metadata = read_origin_stack_metadata(
                        &local.repository_root,
                        &repository,
                        StackMetadataTrust::Verified,
                    )?;
                    let selection = if matches!(request, StackRequest::Open { .. })
                        && metadata
                            .nodes
                            .iter()
                            .any(|node| node.pull_request.is_some())
                    {
                        cached_stack_open_selection(services, &local.workspace_root)?
                    } else {
                        PullRequestStackSelection::default()
                    };
                    let snapshot =
                        PullRequestStackSnapshot::from_metadata(&metadata, &[], &[], selection);
                    let stdout = if let StackRequest::Open { print } = request {
                        open_stack_pull_request(
                            &repository,
                            services,
                            prompts.pull_request_selector,
                            &snapshot,
                            *print,
                        )?
                    } else {
                        render_stack_snapshot(&snapshot, output.color)?
                    };
                    Ok(CommandResult::success(stdout))
                }
                _ => unreachable!("other commands use the normal stack dispatch"),
            };
        }
    }

    let context = local.into_origin_context()?;
    let manager = PullRequestStackManager::new(&context, services, perf.clone(), environment);
    match request {
        StackRequest::Show => {
            progress.status("Loading pull request stack…");
            let snapshot = manager.stored_snapshot(PullRequestStackSelection::default());
            progress.finish();
            Ok(CommandResult::success(render_stack_snapshot(
                &snapshot?,
                output.color,
            )?))
        }
        StackRequest::Open { print } => {
            progress.status("Loading pull request stack…");
            let snapshot = manager.cached_open_snapshot();
            progress.finish();
            Ok(CommandResult::success(open_stack_pull_request(
                &context.origin.github.clone().into(),
                services,
                prompts.pull_request_selector,
                &snapshot?,
                print,
            )?))
        }
        StackRequest::Refresh => {
            progress.status("Refreshing pull request stack…");
            let snapshot = manager.refresh_and_sync_authored_open_pull_requests();
            progress.finish();
            Ok(CommandResult::success(render_stack_snapshot(
                &snapshot?,
                output.color,
            )?))
        }
        StackRequest::Move(request) => StackMoveExecution {
            environment,
            services,
            progress,
            context: &context,
            manager: &manager,
            output,
        }
        .run(request),
        StackRequest::Publish(request) => github_publish::publish(
            StackPublisher {
                environment,
                services,
                progress,
                prompts,
                output,
                perf: &perf,
                target: GitSyncTarget::for_github(&context),
                repository_root: &context.repository_root,
                repository: context.origin.github.clone().into(),
                metadata_trust: StackMetadataTrust::Legacy,
            },
            &request,
            &context,
            &manager,
        ),
        StackRequest::CompleteReviewers(request) => {
            Ok(CommandResult::success(render_stack_reviewer_completion(
                context
                    .config
                    .repo
                    .reviewer_completion_for(&context.origin.github),
                &request.prefix,
            )))
        }
        StackRequest::Status(_)
        | StackRequest::Plan(_)
        | StackRequest::SetReadiness(_)
        | StackRequest::Close(_)
        | StackRequest::Dismiss { .. }
        | StackRequest::Dismissed => {
            unreachable!("handled before GitHub dispatch")
        }
    }
}

/// Renders configured reviewer names for shell completion without constraining CLI input.
fn render_stack_reviewer_completion(
    reviewers: impl IntoIterator<Item = ReviewerTarget>,
    prefix: &str,
) -> String {
    reviewers
        .into_iter()
        .map(|reviewer| reviewer.display_name().to_owned())
        .filter(|reviewer| reviewer.starts_with(prefix))
        .map(|reviewer| format!("{reviewer}\n"))
        .collect()
}

fn run_stack_status_dashboard(
    request: StackStatusRequest,
    environment: &RuntimeEnvironment,
) -> Result<CommandResult, CommandError> {
    let loader_environment = environment.clone();
    let loader_request = request.clone();
    let last = std::sync::Mutex::new(None::<std::sync::Arc<DashboardFrameSnapshot>>);
    let loader: DashboardFrameLoader = std::sync::Arc::new(move |kind| {
        let frame = if kind == DashboardLoadKind::Live {
            let frame = std::sync::Arc::new(
                load_stack_status_dashboard_snapshot(loader_request.clone(), &loader_environment)
                    .map_err(|error| error.to_string())?,
            );
            *last.lock().expect("stack dashboard snapshot") = Some(frame.clone());
            frame
        } else {
            last.lock()
                .expect("stack dashboard snapshot")
                .clone()
                .ok_or_else(|| "No stack status snapshot is available".to_owned())?
        };
        Ok(DashboardFrameSnapshot::new(move |options| {
            frame.render(options)
        }))
    });
    run_interactive_dashboard(
        request.refresh_seconds,
        loader,
        environment,
        pr_actions::PrActionSet::StackStatus,
    )
}

fn load_stack_status_dashboard_snapshot(
    request: StackStatusRequest,
    environment: &RuntimeEnvironment,
) -> Result<DashboardFrameSnapshot, CommandError> {
    let services = ProductionServices::new(environment)?;
    let progress = SilentProgress;
    let perf = PerfLog::from_environment(environment);
    let mut span = perf.start(
        "stack.status.dashboard_frame",
        [
            perf_attr("all", request.all),
            perf_attr("repo_filter_count", request.repo_filters.len()),
            perf_attr("parallelism", request.parallelism),
            perf_attr("format", stack_status_format_label(request.format)),
        ],
    );
    let result = if request.all {
        dashboard_snapshot::load(&request, environment, &services, &progress, &mut span)
    } else {
        load_current_stack_status_dashboard_snapshot(
            request,
            environment,
            &services,
            &progress,
            &perf,
            &mut span,
        )
    };
    if let Err(error) = &result {
        span.record_error(error);
    }
    span.end();
    result
}

fn run_current_stack_status(
    request: &StackStatusRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    output: OutputMode,
    perf: &PerfLog,
) -> Result<CommandResult, CommandError> {
    let mut span = perf.start(
        "stack.status",
        [
            perf_attr("all", false),
            perf_attr("repo_filter_count", request.repo_filters.len()),
            perf_attr("parallelism", request.parallelism),
            perf_attr("format", stack_status_format_label(request.format)),
        ],
    );
    let result = (|| {
        let loaded = load_current_stack_status_view(
            request,
            environment,
            services,
            progress,
            perf,
            &mut span,
        )?;
        progress.finish();
        let entries = std::slice::from_ref(&loaded.entry);
        let entries = if request.format == StackStatusFormat::Human {
            dismissals::view(environment, entries)?
        } else {
            std::borrow::Cow::Borrowed(entries)
        };
        let stdout = span.measure(
            "render",
            [perf_attr(
                "format",
                stack_status_format_label(request.format),
            )],
            || {
                render_stack_status_output(
                    &entries,
                    StackStatusOutputOptions {
                        color: output.color,
                        terminal_width: output.terminal_width,
                        format: request.format,
                    },
                    &loaded.display_names,
                )
            },
        )?;
        Ok(CommandResult::success(stdout))
    })();
    if let Err(error) = &result {
        span.record_error(error);
    }
    span.end();
    result
}

fn load_current_stack_status_dashboard_snapshot(
    request: StackStatusRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    perf: &PerfLog,
    span: &mut PerfSpan,
) -> Result<DashboardFrameSnapshot, CommandError> {
    let loaded =
        load_current_stack_status_view(&request, environment, services, progress, perf, span)?;
    let environment = environment.clone();
    Ok(DashboardFrameSnapshot::new(move |options| {
        let entries = dismissals::view(&environment, std::slice::from_ref(&loaded.entry))
            .map_err(|error| error.to_string())?;
        Ok(render_stack_status(
            &entries,
            options.color,
            options.terminal_width,
            stack_status_layout(options.terminal_width),
            &loaded.display_names,
        ))
    }))
}

/// Loads the same current-checkout view for plain output and dashboard refreshes.
fn load_current_stack_status_view(
    request: &StackStatusRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    perf: &PerfLog,
    span: &mut PerfSpan,
) -> Result<LoadedStackStatusView, CommandError> {
    let local = LocalRepositoryContext::discover(environment)?;
    progress.status(match request.scope {
        StackStatusScope::Everyone => "Loading open review requests…",
        StackStatusScope::Mine => "Loading pull request stack…",
    });
    if let Some(report) = services.live_stack_status(&local, request.scope)? {
        span.set([perf_attr("repo", &report.repository.slug)]);
        let mut entry = GlobalStackStatusEntry::current(local.repository_root.clone(), report);
        entry.display_root = display_path(&local.repository_root, environment);
        if request.scope == StackStatusScope::Mine {
            aliases::load_entry_aliases(
                services,
                &mut entry,
                &local.workspace_root,
                request.format,
            )?;
        }
        let logins = stack_status_entry_user_logins(std::slice::from_ref(&entry));
        let display_names = stack_status_display_names(
            services,
            &local.token_source,
            logins,
            request.format,
            progress,
        );
        return Ok(LoadedStackStatusView {
            entry,
            display_names,
        });
    }

    let context = local.into_origin_context()?;
    span.set([perf_attr("repo", context.origin.github.slug())]);
    let manager = PullRequestStackManager::new(&context, services, perf.clone(), environment);
    StackStatusExecution {
        services,
        progress,
        context: &context,
        manager: &manager,
    }
    .load_status_view(request, span)
}

fn handle_global_stack_status(
    request: StackStatusRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    output: OutputMode,
    perf: &PerfLog,
) -> Result<CommandResult, CommandError> {
    let mut span = perf.start(
        "stack.status",
        [
            perf_attr("all", true),
            perf_attr("repo_filter_count", request.repo_filters.len()),
            perf_attr("parallelism", request.parallelism),
            perf_attr("format", stack_status_format_label(request.format)),
        ],
    );
    let result = handle_global_stack_status_traced(
        request,
        environment,
        services,
        progress,
        output,
        &mut span,
    );
    if let Err(error) = &result {
        span.record_error(error);
    }
    span.end();
    result
}

fn handle_global_stack_status_traced(
    request: StackStatusRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    output: OutputMode,
    span: &mut PerfSpan,
) -> Result<CommandResult, CommandError> {
    let loaded = load_global_stack_status_view(&request, environment, services, progress, span)?;
    progress.finish();
    let entries = if request.format == StackStatusFormat::Human {
        dismissals::view(environment, &loaded.entries)?
    } else {
        std::borrow::Cow::Borrowed(loaded.entries.as_slice())
    };

    let stdout = span.measure(
        "render",
        [perf_attr(
            "format",
            stack_status_format_label(request.format),
        )],
        || {
            render_stack_status_output(
                &entries,
                StackStatusOutputOptions {
                    color: output.color,
                    terminal_width: output.terminal_width,
                    format: request.format,
                },
                &loaded.display_names,
            )
        },
    )?;
    Ok(CommandResult::success(stdout))
}

struct LoadedGlobalStackStatusView {
    entries: Vec<GlobalStackStatusEntry>,
    display_names: BTreeMap<String, String>,
}

fn load_global_stack_status_view(
    request: &StackStatusRequest,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
    span: &mut PerfSpan,
) -> Result<LoadedGlobalStackStatusView, CommandError> {
    progress.status("Discovering repositories…");
    let config = span.measure("discover_config", Vec::new(), || {
        WorkflowConfig::discover_global(environment).map_err(CommandError::from)
    })?;
    let token_source = TokenSource::discover(environment, &config);
    let repositories = span.measure("discover_repositories", Vec::new(), || {
        global_work_repositories(&config, environment).map_err(CommandError::from)
    })?;
    span.set([perf_attr("discovered_repo_count", repositories.len())]);
    let repositories = span.measure(
        "filter_repositories",
        [perf_attr("repo_filter_count", request.repo_filters.len())],
        || {
            filter_work_repositories(&repositories, &request.repo_filters)
                .map_err(CommandError::from)
        },
    )?;
    span.set([perf_attr("selected_repo_count", repositories.len())]);

    if !repositories.is_empty() {
        progress.percentage("Checking stack status", 0, repositories.len());
    }
    let mut entries = span.measure_with_result_attrs(
        "fetch_global_stack_status",
        [
            perf_attr("selected_repo_count", repositories.len()),
            perf_attr("parallelism", request.parallelism),
        ],
        || {
            Ok::<_, CommandError>(services.global_stack_status_entries(
                &repositories,
                request,
                environment,
                progress,
            ))
        },
        |result| {
            result
                .as_ref()
                .map(|entries| vec![perf_attr("entry_count", entries.len())])
                .unwrap_or_default()
        },
    )?;
    span.measure("load_local_aliases", Vec::new(), || {
        aliases::load_global_status_aliases(services, &mut entries, request.format);
        Ok::<_, CommandError>(())
    })?;
    let display_name_logins = stack_status_entry_user_logins(&entries);
    let display_names = span.measure_with_result_attrs(
        "load_display_names",
        [
            perf_attr("format", stack_status_format_label(request.format)),
            perf_attr("login_count", display_name_logins.len()),
        ],
        || {
            Ok::<_, CommandError>(stack_status_display_names(
                services,
                &token_source,
                display_name_logins,
                request.format,
                progress,
            ))
        },
        |result| {
            result
                .as_ref()
                .map(|display_names| vec![perf_attr("display_name_count", display_names.len())])
                .unwrap_or_default()
        },
    )?;

    Ok(LoadedGlobalStackStatusView {
        entries,
        display_names,
    })
}

struct StackStatusExecution<'a> {
    services: &'a dyn CommandServices,
    progress: &'a dyn ProgressSink,
    context: &'a RepositoryContext,
    manager: &'a PullRequestStackManager<'a>,
}

impl StackStatusExecution<'_> {
    fn load_status_view(
        &self,
        request: &StackStatusRequest,
        span: &mut PerfSpan,
    ) -> Result<LoadedStackStatusView, CommandError> {
        self.progress.status("Loading pull request stack…");
        let snapshot = span.measure_with_result_attrs(
            "load_stack_snapshot",
            Vec::new(),
            || {
                self.manager
                    .stored_snapshot(PullRequestStackSelection::default())
            },
            stack_snapshot_result_attrs,
        )?;
        let discovered_pull_requests = span.measure_with_result_attrs(
            "discover_pull_requests",
            Vec::new(),
            || discover_stack_status_pull_requests(self.services, self.context, &snapshot),
            pull_request_discovery_result_attrs,
        )?;
        let numbers = stack_status_pull_request_numbers(&snapshot, &discovered_pull_requests);
        span.set([
            perf_attr("stack_node_count", snapshot.nodes.len()),
            perf_attr("pr_count", numbers.len()),
        ]);

        self.progress.status("Loading GitHub stack status…");
        let fetches = self.services.stack_status_fetches(
            self.context,
            &numbers,
            !snapshot.nodes.is_empty() || !numbers.is_empty(),
        )?;
        if !numbers.is_empty() {
            span.record_step_us(
                "fetch_github_status",
                fetches.fetch_github_status_us,
                [
                    perf_attr("pr_count", numbers.len()),
                    perf_attr("status_count", fetches.statuses.len()),
                ],
                Option::<&CommandError>::None,
            );
        }
        if let Some(duration_us) = fetches.fetch_trunk_status_us {
            span.record_step_us(
                "fetch_trunk_status",
                duration_us,
                stack_status_trunk_attrs(fetches.trunk.as_ref()),
                Option::<&CommandError>::None,
            );
        }

        let statuses = fetches.statuses;
        self.progress.status("Maintaining stack cache…");
        let snapshot = span.measure_with_result_attrs(
            "maintain_stack_metadata",
            [perf_attr("status_count", statuses.len())],
            || {
                self.manager
                    .maintain_status_metadata(&statuses, &discovered_pull_requests)
            },
            stack_snapshot_result_attrs,
        )?;
        let trunk = (!snapshot.nodes.is_empty())
            .then_some(fetches.trunk)
            .flatten();
        let report =
            domain::pull_request_stack_status_report(self.context, snapshot, statuses, trunk);
        let mut entry =
            GlobalStackStatusEntry::current(self.context.repository_root.clone(), report.into());
        span.measure("load_local_aliases", Vec::new(), || {
            aliases::load_entry_aliases(
                self.services,
                &mut entry,
                &self.context.workspace_root,
                request.format,
            )
            .map_err(CommandError::from)
        })?;
        let display_name_logins = stack_status_entry_user_logins(std::slice::from_ref(&entry));
        let display_names = span.measure_with_result_attrs(
            "load_display_names",
            [
                perf_attr("format", stack_status_format_label(request.format)),
                perf_attr("login_count", display_name_logins.len()),
            ],
            || {
                Ok::<_, CommandError>(stack_status_display_names(
                    self.services,
                    &self.context.token_source,
                    display_name_logins,
                    request.format,
                    self.progress,
                ))
            },
            |result| {
                result
                    .as_ref()
                    .map(|display_names| vec![perf_attr("display_name_count", display_names.len())])
                    .unwrap_or_default()
            },
        )?;

        Ok(LoadedStackStatusView {
            entry,
            display_names,
        })
    }
}

struct LoadedStackStatusView {
    entry: GlobalStackStatusEntry,
    display_names: BTreeMap<String, String>,
}

fn stack_status_trunk_attrs(trunk: Option<&RemoteStatusReport>) -> Vec<PerfAttr> {
    let mut attrs = vec![perf_attr("mode", "branch_head")];
    if let Some(trunk) = trunk {
        attrs.extend([
            perf_attr("state", trunk.comparison.github_label()),
            perf_attr("counts_exact", trunk.comparison.counts_exact),
            perf_attr("local_ahead_by", trunk.local_ahead_by),
            perf_attr("github_ahead_by", trunk.comparison.remote_ahead_by),
            perf_attr("github_behind_by", trunk.comparison.remote_behind_by),
        ]);
    }
    attrs
}

struct StackMoveExecution<'a> {
    environment: &'a RuntimeEnvironment,
    services: &'a dyn CommandServices,
    progress: &'a dyn ProgressSink,
    context: &'a RepositoryContext,
    manager: &'a PullRequestStackManager<'a>,
    output: OutputMode,
}

impl StackMoveExecution<'_> {
    fn run(&self, request: StackMoveRequest) -> Result<CommandResult, CommandError> {
        self.progress
            .status(stack_move_load_status(&request.revisions));
        self.manager.refresh_local_stack_metadata()?;
        let old_selection = self.stack_move_sync_selection(&request.revisions)?;

        self.progress.status(stack_move_status(&request.revisions));
        let outcome = self.services.move_stack(
            &self.context.workspace_root,
            &request.revisions,
            &request.target,
        )?;

        self.progress.status("Fetching origin…");
        let fetch = self.services.fetch_origin_with_options(
            &GitSyncTarget::for_github(self.context),
            FetchOptions::default(),
        )?;
        self.progress.status("Refreshing local stack metadata…");
        self.manager.refresh_local_stack_metadata()?;
        self.progress.status("Selecting affected stack bookmarks…");
        let new_selection = if request.revisions.is_empty() {
            self.manager.sync_selection_for_selector(None)?
        } else {
            self.manager
                .sync_selection_for_branches(&old_selection.branches)?
        };
        let branches = affected_stack_branches(&old_selection, &new_selection);
        self.progress.status("Pushing stack bookmarks…");
        let push = push_syncable_stack_branches(self.context, self.services, &branches)?;
        self.progress.status("Syncing pull request descriptions…");
        let pull_requests = self
            .manager
            .sync_pull_requests_with_metadata(&push.pushed, &new_selection.metadata)?;
        self.progress.finish();

        let report = domain::sync_report(self.context, fetch, None, push, pull_requests);
        let mut stdout = render_stack_move(&outcome, &request.target, &request.revisions);
        stdout.push_str(&render_sync(
            &report,
            self.environment.current_dir(),
            self.output.color,
        )?);
        let exit_code = if stack_sync_report_has_conflicts(&report) {
            1
        } else {
            0
        };
        Ok(CommandResult::with_exit_code(stdout, exit_code))
    }

    fn stack_move_sync_selection(
        &self,
        revisions: &[String],
    ) -> Result<PullRequestStackSyncSelection, CommandError> {
        if revisions.is_empty() {
            self.manager.sync_selection_for_selector(None)
        } else {
            self.manager.sync_selection_for_selectors(revisions)
        }
    }
}

pub(super) fn add_projected_stack_context_to_existing_plans(plans: &mut [PullRequestPlan]) {
    if plans.len() <= 1
        || plans
            .iter()
            .any(|plan| plan.details.existing_pull_request.is_none())
    {
        return;
    }

    let projected_pull_requests = plans
        .iter()
        .filter_map(projected_pull_request_for_plan)
        .collect::<Vec<_>>();
    let metadata =
        stack_metadata_from_pull_requests(&projected_pull_requests, &StackMetadata::default());
    for (plan, pull_request) in plans.iter_mut().zip(projected_pull_requests.iter()) {
        plan.details.body = domain::pull_request_body_with_stack_context(
            &plan.details.body,
            &metadata,
            pull_request,
            &plan.repository.github_url,
        );
    }
}

fn projected_pull_request_for_plan(plan: &PullRequestPlan) -> Option<PullRequestRecord> {
    let existing = plan.details.existing_pull_request.as_ref()?;
    Some(PullRequestRecord {
        number: existing.number,
        title: plan.details.title.clone(),
        body: Some(plan.details.body.clone()),
        head_branch: plan.details.bookmark.branch.clone(),
        base_branch: plan.details.base.clone(),
        html_url: existing.html_url.clone(),
        draft: plan.details.draft,
        merged: existing.merged,
        reviewers: existing.reviewers.clone(),
    })
}

fn stack_publish_changed_files(facts: &StackPublishFacts, indexes: &[usize]) -> Vec<String> {
    let mut changed_files = indexes
        .iter()
        .flat_map(|index| facts.nodes[*index].workspace.changed_files.clone())
        .collect::<Vec<_>>();
    changed_files.sort();
    changed_files.dedup();
    changed_files
}

fn non_empty_stack_publish_facts(
    mut facts: StackPublishFacts,
) -> Result<StackPublishFacts, CommandError> {
    facts.publish_indexes = facts
        .publish_indexes
        .iter()
        .copied()
        .filter(|index| stack_publish_node_has_changes(&facts.nodes[*index]))
        .collect();
    if facts.publish_indexes.is_empty() {
        return Err(WorkflowError::EmptyPullRequestChange.into());
    }
    facts.metrics.publish_count = facts.publish_indexes.len();
    Ok(facts)
}

/// Selects the working-copy change by default, expanding it only for full-stack publication.
fn stack_publish_selection(revisions: &[String], apply_to_stack: bool) -> StackPublishSelection {
    match (revisions, apply_to_stack) {
        ([], false) => StackPublishSelection::ExplicitRevisions {
            revisions: vec!["@".to_owned()],
        },
        ([], true) => StackPublishSelection::InferredStack { anchor: None },
        ([anchor], true) => StackPublishSelection::InferredStack {
            anchor: Some(anchor.clone()),
        },
        _ => StackPublishSelection::ExplicitRevisions {
            revisions: revisions.to_vec(),
        },
    }
}

fn validate_stack_publish_intent(
    facts: &StackPublishFacts,
    request: &StackPublishRequest,
    intent_indexes: &BTreeSet<usize>,
) -> Result<(), CommandError> {
    if !intent_indexes.is_empty() {
        return Ok(());
    }

    let has_bare_readiness =
        readiness_selects_all(&request.ready) || readiness_selects_all(&request.draft);
    let has_explicit_intent = request.task_id.is_some()
        || !request.labels.is_empty()
        || !request.reviewers.is_empty()
        || !request.fixes.is_empty()
        || request.fixes_attached
        || has_bare_readiness;
    if has_explicit_intent {
        return Err(stack_publish_intent_usage_error(format!(
            "publish intent flags require a current commit or single selected revision; selected {}",
            stack_publish_index_summary(facts, &facts.publish_indexes),
        )));
    }

    Ok(())
}

fn validate_stack_publish_fixes(
    facts: &StackPublishFacts,
    fixes: &[String],
    fixes_attached: bool,
    task_id: Option<&str>,
    intent_indexes: &BTreeSet<usize>,
) -> Result<(), CommandError> {
    if fixes.is_empty() && !fixes_attached {
        return Ok(());
    }
    if intent_indexes.len() != 1 {
        return Err(stack_publish_fixes_usage_error(
            "--fixes requires a current commit or single selected revision",
        ));
    }
    let intent_index = *intent_indexes
        .iter()
        .next()
        .expect("length check ensures one intent index");
    if fixes_attached {
        let workspace = &facts.nodes[intent_index].workspace;
        if domain::pull_request_work_ids_from_description(
            &workspace.target_change.description,
            task_id,
            fixes,
        )
        .is_empty()
        {
            return Err(stack_publish_fixes_usage_error(
                "--fixes without WORK_ID requires a task id or ticket prefix in the selected commit title",
            ));
        }
    }

    Ok(())
}

fn stack_publish_intent_usage_error(message: impl Into<String>) -> CommandError {
    CommandError::Usage(clap::Error::raw(ErrorKind::ValueValidation, message.into()))
}

fn stack_publish_fixes_usage_error(message: impl Into<String>) -> CommandError {
    CommandError::Usage(clap::Error::raw(ErrorKind::ValueValidation, message.into()))
}

fn stack_publish_index_summary(facts: &StackPublishFacts, indexes: &[usize]) -> String {
    indexes
        .iter()
        .map(|index| {
            let change = &facts.nodes[*index].workspace.target_change;
            format!("{} ({})", change.short_commit_id, change.change_id)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn stack_plan_selection(revisions: &[String]) -> StackPlanSelection {
    if revisions.is_empty() {
        StackPlanSelection::InferredStack { anchor: None }
    } else {
        StackPlanSelection::ExplicitRevisions {
            revisions: revisions.to_vec(),
        }
    }
}

fn render_stack_plan(facts: &StackPlanFacts) -> Result<String, CommandError> {
    let selected = facts
        .selected_indexes
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    let root = facts
        .nodes
        .iter()
        .position(|node| node.parent_index.is_none())
        .unwrap_or(0);
    let mut output = format!(
        "Stack plan: {} commits, {} selected\nBase: {} @ {}\nRoot: {} {}\n\n",
        facts.nodes.len(),
        facts.selected_indexes.len(),
        facts.trunk.branch,
        facts.trunk.short_commit_id,
        facts.nodes[root].workspace.target_change.short_commit_id,
        stack_plan_title(&facts.nodes[root]),
    );
    for (prefix, index) in stack_plan_rows(facts) {
        let marker = if selected.contains(&index) {
            "◉"
        } else {
            "◯"
        };
        let role = if selected.contains(&index) {
            "selected"
        } else {
            "context"
        };
        let node = &facts.nodes[index];
        output.push_str(&format!(
            "{prefix}{marker} {} {}  {role}\n",
            node.workspace.target_change.short_commit_id,
            stack_plan_title(node),
        ));
    }
    output.push_str("\nSelected revisions share one stack root. Publish would create/update PRs for selected rows.\n");
    Ok(output)
}

fn stack_plan_title(node: &crate::jj::StackPlanNodeFacts) -> &str {
    node.workspace
        .target_change
        .description
        .lines()
        .find_map(|line| {
            let line = line.trim();
            (!line.is_empty()).then_some(line)
        })
        .unwrap_or("(no description)")
}

fn stack_plan_rows(facts: &StackPlanFacts) -> Vec<(String, usize)> {
    let mut children = vec![Vec::new(); facts.nodes.len()];
    let mut roots = Vec::new();
    for (index, node) in facts.nodes.iter().enumerate() {
        match node.parent_index {
            Some(parent) => children[parent].push(index),
            None => roots.push(index),
        }
    }

    let mut rows = Vec::new();
    append_stack_plan_rows(&mut rows, &children, &roots, "", 0);
    rows
}

fn append_stack_plan_rows(
    rows: &mut Vec<(String, usize)>,
    children: &[Vec<usize>],
    indexes: &[usize],
    prefix: &str,
    depth: usize,
) {
    for (position, index) in indexes.iter().copied().enumerate() {
        let last = position + 1 == indexes.len();
        let connector = if depth == 0 {
            String::new()
        } else if last {
            "└ ".to_owned()
        } else {
            "├ ".to_owned()
        };
        rows.push((format!("{prefix}{connector}"), index));
        let child_prefix = if depth == 0 {
            String::new()
        } else if last {
            format!("{prefix}  ")
        } else {
            format!("{prefix}│ ")
        };
        append_stack_plan_rows(rows, children, &children[index], &child_prefix, depth + 1);
    }
}

fn push_bookmarks_result_attrs(result: &Result<PushBookmarksOutcome, JjError>) -> Vec<PerfAttr> {
    match result {
        Ok(outcome) => push_bookmarks_metric_attrs(&outcome.metrics),
        Err(_) => Vec::new(),
    }
}

fn record_push_bookmarks_metrics(span: &mut PerfSpan, metrics: &PushBookmarksMetrics) {
    let attrs = push_bookmarks_metric_attrs(metrics);
    record_push_bookmarks_metric_step(
        span,
        "classify_updates",
        metrics.classify_updates_us,
        attrs.clone(),
    );
    record_push_bookmarks_metric_step(
        span,
        "pushed_commits_for_updates",
        metrics.pushed_commits_for_updates_us,
        attrs.clone(),
    );
    record_push_bookmarks_metric_step(
        span,
        "git_push_refs",
        metrics.git_push_refs_us,
        attrs.clone(),
    );
    record_push_bookmarks_metric_step(
        span,
        "commit_transaction",
        metrics.commit_transaction_us,
        attrs.clone(),
    );
    record_push_bookmarks_metric_step(span, "total", metrics.total_us, attrs);
}

fn push_bookmarks_metric_attrs(metrics: &PushBookmarksMetrics) -> Vec<PerfAttr> {
    vec![
        perf_attr("branch_count", metrics.branch_count),
        perf_attr("update_count", metrics.update_count),
        perf_attr("no_op_branch_count", metrics.no_op_branch_count),
        perf_attr("pushed_ref_count", metrics.pushed_ref_count),
        perf_attr("pushed_commit_count", metrics.pushed_commit_count),
        perf_attr("jj_total_us", metrics.total_us),
    ]
}

fn record_push_bookmarks_metric_step(
    span: &mut PerfSpan,
    phase: &str,
    duration_us: u64,
    attrs: Vec<PerfAttr>,
) {
    span.record_step_us(
        format!("push_bookmarks.{phase}"),
        duration_us,
        attrs,
        None::<&CommandError>,
    );
}

fn pull_request_plan_result_attrs(result: &Result<PullRequestPlan, CommandError>) -> Vec<PerfAttr> {
    match result {
        Ok(plan) => vec![
            perf_attr("branch", &plan.details.bookmark.branch),
            perf_attr("base", &plan.details.base),
            perf_attr("existing_pr", plan.details.existing_pull_request.is_some()),
            perf_attr("base_pr", plan.details.base_pull_request.is_some()),
            perf_attr(
                "reviewer_candidate_count",
                plan.details.reviewer_candidates.len(),
            ),
        ],
        Err(_) => Vec::new(),
    }
}

fn pull_request_action_name(action: PullRequestAction) -> &'static str {
    match action {
        PullRequestAction::Created => "created",
        PullRequestAction::Updated => "updated",
    }
}

fn record_stack_publish_metrics(span: &mut PerfSpan, metrics: &StackPublishMetrics) {
    let attrs = stack_publish_metric_attrs(metrics);
    record_stack_publish_metric_step(
        span,
        "target_resolution",
        metrics.target_resolution_us,
        attrs.clone(),
    );
    record_stack_publish_metric_step(
        span,
        "resolve_revisions",
        metrics.resolve_revisions_us,
        attrs.clone(),
    );
    record_stack_publish_metric_step(
        span,
        "resolve_trunk",
        metrics.resolve_trunk_us,
        attrs.clone(),
    );
    record_stack_publish_metric_step(
        span,
        "linear_stack_path",
        metrics.linear_stack_path_us,
        attrs.clone(),
    );
    record_stack_publish_metric_step(
        span,
        "collect_child_ids",
        metrics.collect_child_ids_us,
        attrs.clone(),
    );
    record_stack_publish_metric_step(
        span,
        "load_child_commit",
        metrics.load_child_commit_us,
        attrs.clone(),
    );
    record_stack_publish_metric_step(
        span,
        "workspace_facts",
        metrics.workspace_facts_us,
        attrs.clone(),
    );
    record_stack_publish_metric_step(span, "total", metrics.total_us, attrs);
}

fn stack_publish_metric_attrs(metrics: &StackPublishMetrics) -> Vec<PerfAttr> {
    vec![
        perf_attr("target_resolution_count", metrics.target_resolution_count),
        perf_attr("resolved_revision_count", metrics.resolved_revision_count),
        perf_attr("resolved_trunk_count", metrics.resolved_trunk_count),
        perf_attr("stack_path_count", metrics.stack_path_count),
        perf_attr("collected_child_count", metrics.collected_child_count),
        perf_attr("loaded_child_count", metrics.loaded_child_count),
        perf_attr("workspace_fact_count", metrics.workspace_fact_count),
        perf_attr("node_count", metrics.node_count),
        perf_attr("publish_count", metrics.publish_count),
        perf_attr("jj_total_us", metrics.total_us),
    ]
}

fn record_stack_publish_metric_step(
    span: &mut PerfSpan,
    phase: &str,
    duration_us: u64,
    attrs: Vec<PerfAttr>,
) {
    span.record_step_us(
        format!("stack_publish_facts.{phase}"),
        duration_us,
        attrs,
        None::<&CommandError>,
    );
}

fn stack_publish_intent_indexes(
    facts: &StackPublishFacts,
    apply_to_stack: bool,
) -> BTreeSet<usize> {
    if apply_to_stack {
        return facts.publish_indexes.iter().copied().collect();
    }
    if let Some(anchor_index) = facts
        .anchor_index
        .filter(|index| facts.publish_indexes.contains(index))
    {
        return BTreeSet::from([anchor_index]);
    }
    match facts.publish_indexes.as_slice() {
        [index] => BTreeSet::from([*index]),
        _ => BTreeSet::new(),
    }
}

fn stack_publish_fix_intent_indexes(
    facts: &StackPublishFacts,
    request: &StackPublishRequest,
    intent_indexes: &BTreeSet<usize>,
) -> BTreeSet<usize> {
    if request.fixes.is_empty() && !request.fixes_attached {
        return BTreeSet::new();
    }
    if request.apply_to_stack {
        return facts.publish_indexes.last().copied().into_iter().collect();
    }
    intent_indexes.clone()
}

fn stack_publish_confirmation_indexes(
    intent_indexes: &BTreeSet<usize>,
    readiness: &BTreeMap<usize, PullRequestReadiness>,
) -> BTreeSet<usize> {
    intent_indexes
        .iter()
        .copied()
        .chain(readiness.keys().copied())
        .collect()
}

fn stack_publish_task_ids_by_index(
    intent_indexes: &BTreeSet<usize>,
    task_id: Option<&str>,
) -> BTreeMap<usize, String> {
    let Some(task_id) = task_id else {
        return BTreeMap::new();
    };
    intent_indexes
        .iter()
        .map(|index| (*index, task_id.to_owned()))
        .collect()
}

fn stack_publish_intent_plan_positions(
    facts: &StackPublishFacts,
    intent_indexes: &BTreeSet<usize>,
) -> BTreeSet<usize> {
    facts
        .publish_indexes
        .iter()
        .enumerate()
        .filter_map(|(position, index)| intent_indexes.contains(index).then_some(position))
        .collect()
}

fn stable_stack_publish_selection(
    selection: &StackPublishSelection,
    facts: &StackPublishFacts,
) -> StackPublishSelection {
    match selection {
        StackPublishSelection::InferredStack { .. } => StackPublishSelection::InferredStack {
            anchor: facts
                .anchor_index
                .map(|index| facts.nodes[index].workspace.target_change.change_id.clone()),
        },
        StackPublishSelection::ExplicitRevisions { .. } => {
            StackPublishSelection::ExplicitRevisions {
                revisions: facts
                    .publish_indexes
                    .iter()
                    .map(|index| {
                        facts.nodes[*index]
                            .workspace
                            .target_change
                            .change_id
                            .clone()
                    })
                    .collect(),
            }
        }
    }
}

fn stack_publish_base(
    facts: &StackPublishFacts,
    index: usize,
    planned_branches: &BTreeMap<usize, String>,
) -> Option<String> {
    let mut skipped_empty_bookmarks = BTreeSet::new();
    let mut parent = facts.nodes[index].parent_index;
    while let Some(parent_index) = parent {
        if let Some(branch) = planned_branches.get(&parent_index) {
            return Some(branch.clone());
        }
        let parent_node = &facts.nodes[parent_index];
        if stack_publish_node_has_changes(parent_node) {
            if let Some(branch) = parent_node.workspace.local_bookmarks_at_target.first() {
                return Some(branch.clone());
            }
        } else {
            skipped_empty_bookmarks.extend(parent_node.workspace.local_bookmarks_at_target.clone());
        }
        parent = parent_node.parent_index;
    }
    facts.nodes[index]
        .workspace
        .nearest_ancestor_bookmark
        .clone()
        .filter(|bookmark| !skipped_empty_bookmarks.contains(bookmark))
}

fn stack_publish_node_has_changes(node: &StackPublishNodeFacts) -> bool {
    !node.workspace.target_change.is_empty && !node.workspace.changed_files.is_empty()
}

fn affected_stack_branches(
    old_selection: &PullRequestStackSyncSelection,
    new_selection: &PullRequestStackSyncSelection,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut branches = Vec::new();
    for branch in old_selection.branches.iter().chain(&new_selection.branches) {
        if seen.insert(branch.clone()) {
            branches.push(branch.clone());
        }
    }
    branches
}

fn stack_sync_report_has_conflicts(report: &SyncReport) -> bool {
    report
        .fetch
        .rebased_commits
        .iter()
        .any(|commit| commit.has_conflict)
        || !report.skipped_conflicted_bookmarks.is_empty()
}

fn render_stack_move(
    outcome: &StackMoveOutcome,
    target: &StackMoveTarget,
    revisions: &[String],
) -> String {
    let target_label = match target {
        StackMoveTarget::Onto(target) => target.as_str(),
        StackMoveTarget::Trunk => "trunk",
    };
    let subject = stack_move_subject(revisions, outcome);
    if outcome.source_short_commit_ids.is_empty() {
        return format!("No {subject} to move onto {target_label}\n");
    }
    if outcome.rebased_commits == 0 {
        format!("Stack unchanged: {subject} is already on {target_label}\n")
    } else {
        format!(
            "Moved {subject} from {} onto {target_label}\n",
            stack_move_source_label(&outcome.source_short_commit_ids)
        )
    }
}

fn stack_move_load_status(revisions: &[String]) -> &'static str {
    if revisions.is_empty() {
        "Loading current stack…"
    } else {
        "Loading selected revisions…"
    }
}

fn stack_move_status(revisions: &[String]) -> &'static str {
    if revisions.is_empty() {
        "Moving current stack…"
    } else {
        "Moving selected revisions…"
    }
}

fn stack_move_subject(revisions: &[String], outcome: &StackMoveOutcome) -> &'static str {
    if revisions.is_empty() {
        "current stack"
    } else if revisions.len() == 1 && outcome.source_short_commit_ids.len() == 1 {
        "selected revision"
    } else {
        "selected revisions"
    }
}

fn stack_move_source_label(short_commit_ids: &[String]) -> String {
    match short_commit_ids {
        [] => String::new(),
        [short_commit_id] => short_commit_id.clone(),
        [first, rest @ ..] => format!("{first} and {} more", rest.len()),
    }
}

/// Prioritizes the stack containing the current local bookmark in the offline picker.
pub(super) fn cached_stack_open_selection(
    services: &dyn CommandServices,
    workspace_root: &Path,
) -> Result<PullRequestStackSelection, CommandError> {
    Ok(services
        .pull_request_candidate_bookmarks(workspace_root, None)?
        .first()
        .map(|branch| PullRequestStackSelection::branch(branch.clone()))
        .unwrap_or_default())
}

fn open_stack_pull_request(
    repository: &RequestRepository,
    services: &dyn CommandServices,
    selector: &dyn PullRequestSelector,
    snapshot: &PullRequestStackSnapshot,
    print: bool,
) -> Result<String, CommandError> {
    let choices = pull_request_choice_rows(snapshot);
    if choices.is_empty() {
        return Err(WorkflowError::MissingLocalBookmarkPullRequests {
            repository: repository.slug.clone(),
        }
        .into());
    }

    let selected = match selector.select_pull_request(&choices) {
        Ok(selected) => selected,
        Err(PullRequestSelectionError::Cancelled) => return Ok("cancelled\n".to_owned()),
        Err(error) => return Err(error.into()),
    };
    let url = selected
        .html_url
        .unwrap_or_else(|| repository.request_url(selected.number));
    if print {
        return Ok(format!("{url}\n"));
    }

    services.open_url(&url)?;
    Ok(format!("Opened: {url}\n"))
}

#[derive(Debug, Clone, Copy)]
struct StackStatusOutputOptions {
    color: bool,
    terminal_width: Option<usize>,
    format: StackStatusFormat,
}

fn render_stack_status_output(
    entries: &[GlobalStackStatusEntry],
    options: StackStatusOutputOptions,
    display_names: &BTreeMap<String, String>,
) -> Result<String, CommandError> {
    match options.format {
        StackStatusFormat::Human => Ok(render_stack_status(
            entries,
            options.color,
            options.terminal_width,
            stack_status_layout(options.terminal_width),
            display_names,
        )
        .text),
        StackStatusFormat::Json => Ok(render_stack_status_json(entries)),
    }
}

fn stack_status_display_names(
    services: &dyn CommandServices,
    token_source: &TokenSource,
    logins: Vec<String>,
    format: StackStatusFormat,
    progress: &dyn ProgressSink,
) -> BTreeMap<String, String> {
    if format != StackStatusFormat::Human || logins.is_empty() {
        return BTreeMap::new();
    }
    progress.status("Loading user names…");
    services.github_user_display_names(token_source, &logins)
}

fn stack_status_entry_user_logins(entries: &[GlobalStackStatusEntry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|entry| entry.result.as_ref().ok())
        .filter(|report| report.kind == RequestKind::Pull)
        .flat_map(|report| &report.rows)
        .flat_map(|row| {
            row.value
                .author
                .iter()
                .chain(row.value.reviewers.iter().map(|reviewer| &reviewer.person))
        })
        .map(|person| person.login.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn stack_status_pull_request_numbers(
    snapshot: &PullRequestStackSnapshot,
    discovered_pull_requests: &[PullRequestRecord],
) -> Vec<u64> {
    let mut seen = BTreeSet::new();
    snapshot
        .nodes
        .iter()
        .filter_map(PullRequestStackNode::pull_request_number)
        .chain(
            discovered_pull_requests
                .iter()
                .map(|pull_request| pull_request.number),
        )
        .filter(|number| seen.insert(*number))
        .collect()
}

/// Discovers authored PRs independently of local commits, then resolves uncached stack branches.
fn discover_stack_status_pull_requests(
    services: &dyn CommandServices,
    context: &RepositoryContext,
    snapshot: &PullRequestStackSnapshot,
) -> Result<Vec<PullRequestRecord>, CommandError> {
    let author = services.authenticated_login(&context.token_source)?;
    let mut pull_requests = services.authored_open_pull_requests(context, &author)?;
    let mut seen = pull_requests
        .iter()
        .map(|pr| pr.head_branch.clone())
        .collect::<BTreeSet<_>>();
    for branch in snapshot
        .nodes
        .iter()
        .filter(|node| node.pull_request_number().is_none())
        .map(|node| node.branch.as_str())
        .filter(|branch| seen.insert((*branch).to_owned()))
    {
        if let Some(pull_request) = services.find_pull_request_for_head(context, branch)? {
            pull_requests.push(pull_request);
        }
    }
    Ok(pull_requests)
}

fn stack_snapshot_result_attrs(
    result: &Result<PullRequestStackSnapshot, CommandError>,
) -> Vec<PerfAttr> {
    result
        .as_ref()
        .map(|snapshot| {
            vec![
                perf_attr("stack_node_count", snapshot.nodes.len()),
                perf_attr(
                    "pr_count",
                    stack_status_pull_request_numbers(snapshot, &[]).len(),
                ),
            ]
        })
        .unwrap_or_default()
}

fn pull_request_discovery_result_attrs(
    result: &Result<Vec<PullRequestRecord>, CommandError>,
) -> Vec<PerfAttr> {
    result
        .as_ref()
        .map(|pull_requests| vec![perf_attr("discovered_pr_count", pull_requests.len())])
        .unwrap_or_default()
}

fn stack_status_format_label(format: StackStatusFormat) -> &'static str {
    match format {
        StackStatusFormat::Human => "human",
        StackStatusFormat::Json => "json",
    }
}

fn render_stack_snapshot(
    snapshot: &PullRequestStackSnapshot,
    color: bool,
) -> Result<String, CommandError> {
    if snapshot.nodes.is_empty() {
        return Ok("No stack state\n".to_owned());
    }

    let mut output = String::new();
    for row in stack_snapshot_rows(snapshot, color) {
        output.push_str(&row);
        output.push('\n');
    }
    Ok(output)
}

fn stack_snapshot_rows(snapshot: &PullRequestStackSnapshot, color: bool) -> Vec<String> {
    snapshot
        .rows()
        .into_iter()
        .map(|row| render_stack_row_label(row, color))
        .collect()
}

#[cfg(test)]
pub(super) fn stack_metadata_rows(nodes: &[StackMetadataNode]) -> Vec<String> {
    let metadata = StackMetadata {
        version: 1,
        work_item_handler_runs: Vec::new(),
        nodes: nodes.to_vec(),
    };
    let snapshot = PullRequestStackSnapshot::from_metadata(
        &metadata,
        &[],
        &[],
        PullRequestStackSelection::default(),
    );
    stack_snapshot_rows(&snapshot, false)
}
