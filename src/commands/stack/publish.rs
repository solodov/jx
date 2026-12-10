use super::*;

/// Runs the operator-facing publish workflow against one resolved checkout.
pub(super) struct StackPublisher<'a> {
    pub(super) environment: &'a RuntimeEnvironment,
    pub(super) services: &'a dyn CommandServices,
    pub(super) progress: &'a dyn ProgressSink,
    pub(super) prompts: &'a PromptHandlers<'a>,
    pub(super) target: GitSyncTarget<'a>,
    pub(super) repository_root: &'a Path,
    pub(super) repository: RequestRepository,
    pub(super) metadata_trust: StackMetadataTrust,
    pub(super) output: OutputMode,
    pub(super) perf: &'a PerfLog,
}

/// Provider-specific planning and writes used by stack publish, not a repository API.
pub(super) trait PublishAdapter {
    type Plan: StackPublishPlan;
    type Report: PublishReport;

    fn prepare(
        &self,
        selection: StackPublishSelection,
        task_id: Option<&str>,
        request: &StackPublishRequest,
    ) -> Result<(StackPublishFacts, Vec<PullRequestEventEffect>), CommandError>;

    fn plan(
        &self,
        inputs: PublishPlanInputs<'_>,
        span: &mut PerfSpan,
    ) -> Result<Vec<Self::Plan>, CommandError>;

    fn reviewer_names(
        &mut self,
        plans: &[Self::Plan],
        logins: &[String],
        progress: &dyn ProgressSink,
        span: &mut PerfSpan,
    ) -> Result<BTreeMap<String, String>, CommandError>;

    fn prepare_reviewers(&self, _plans: &mut [Self::Plan]) -> Result<(), CommandError> {
        Ok(())
    }

    fn write_request(
        &self,
        plan: Self::Plan,
        branch: publish_git::PublishedBranch,
        metadata_only: bool,
        event_handlers: bool,
    ) -> Result<Self::Report, CommandError>;

    fn finish(
        &self,
        completed: CompletedPublish<'_, Self::Report>,
        span: &mut PerfSpan,
    ) -> Result<PullRequestStackPublishUpdate, CommandError>;
}

pub(super) trait PublishReport {
    fn pull_request(&self) -> &PullRequestRecord;
    fn base_pull_request(&self) -> Option<&PullRequestRecord>;
    fn action(&self) -> PullRequestAction;

    fn append_events(&self, _output: &mut String, _services: &dyn CommandServices, _color: bool) {}

    fn additional_metrics(&self) -> Vec<PerfAttr> {
        Vec::new()
    }
}

pub(super) struct PublishPlanInputs<'a> {
    pub(super) facts: &'a StackPublishFacts,
    pub(super) task_ids: &'a BTreeMap<usize, String>,
    pub(super) intent_indexes: &'a BTreeSet<usize>,
    pub(super) readiness: &'a BTreeMap<usize, PullRequestReadiness>,
    pub(super) request: &'a StackPublishRequest,
}

pub(super) struct CompletedPublish<'a, R> {
    pub(super) reports: &'a [R],
    pub(super) context_only: &'a [PullRequestRecord],
    pub(super) metadata: &'a StackMetadata,
    pub(super) request: &'a StackPublishRequest,
    pub(super) fix_intent_branches: &'a BTreeSet<String>,
}

impl StackPublisher<'_> {
    /// Publishes in parent-first order and retains successes if a later write fails.
    pub(super) fn run<A: PublishAdapter>(
        &self,
        mut adapter: A,
        request: &StackPublishRequest,
    ) -> Result<CommandResult, CommandError> {
        let mut span = self.perf.start(
            "stack.publish",
            [
                perf_attr("repo", &self.repository.slug),
                perf_attr("host", &self.repository.host),
                perf_attr("revision_count", request.revisions.len()),
                perf_attr("explicit_revisions", !request.revisions.is_empty()),
                perf_attr("label_count", request.labels.len()),
                perf_attr("reviewer_arg_count", request.reviewers.len()),
                perf_attr("fixes_count", request.fixes.len()),
                perf_attr("fixes_attached", request.fixes_attached),
                perf_attr("ready_selector_count", request.ready.len()),
                perf_attr("draft_selector_count", request.draft.len()),
                perf_attr("event_handlers", !request.no_event_handlers),
            ],
        );
        let result = self.run_traced(&mut adapter, request, &mut span);
        if let Err(error) = &result {
            span.record_error(error);
        }
        span.end();
        result
    }

    fn run_traced<A: PublishAdapter>(
        &self,
        adapter: &mut A,
        request: &StackPublishRequest,
        span: &mut PerfSpan,
    ) -> Result<CommandResult, CommandError> {
        let mut metadata = read_origin_stack_metadata(
            self.repository_root,
            &self.repository,
            self.metadata_trust,
        )?;
        let task_id = match (&request.task_id, request.no_task_id) {
            (Some(task_id), _) => Some(task_id.clone()),
            (None, true) => None,
            (None, false) if request.fixes.len() == 1 => request.fixes.first().cloned(),
            (None, false) => read_workspace_metadata(self.target.workspace_root)?.task_id,
        };
        span.set([perf_attr("has_task_id", task_id.is_some())]);
        self.progress.status("Loading publish stack…");
        let revisions = self.resolve_revisions(&request.revisions)?;
        let selection = stack_publish_selection(&revisions, request.apply_to_stack);
        let (facts, prepare_effects) = span.measure(
            "load_publish_stack",
            [perf_attr("revision_count", request.revisions.len())],
            || adapter.prepare(selection, task_id.as_deref(), request),
        )?;
        record_stack_publish_metrics(span, &facts.metrics);
        let intent_indexes = stack_publish_intent_indexes(&facts, request.apply_to_stack);
        let fix_intent_indexes = stack_publish_fix_intent_indexes(&facts, request, &intent_indexes);
        span.set([
            perf_attr("stack_node_count", facts.nodes.len()),
            perf_attr("publish_count", facts.publish_indexes.len()),
            perf_attr("prepare_effect_count", prepare_effects.len()),
            perf_attr("intent_count", intent_indexes.len()),
            perf_attr("fix_intent_count", fix_intent_indexes.len()),
        ]);
        let readiness = stack_readiness_by_index(&facts, request, &intent_indexes, |revision| {
            let selection = StackPublishSelection::ExplicitRevisions {
                revisions: self.resolve_revisions(&[revision.to_owned()])?,
            };
            span.measure(
                "resolve_readiness_selector",
                [perf_attr("selector", revision)],
                || self.services.stack_publish_facts(&self.target, &selection),
            )
            .map_err(CommandError::from)
        })?;
        let confirmation_indexes = stack_publish_confirmation_indexes(&intent_indexes, &readiness);
        span.set([
            perf_attr("readiness_override_count", readiness.len()),
            perf_attr("confirmation_count", confirmation_indexes.len()),
        ]);
        self.progress.status("Planning pull requests…");
        let task_ids = stack_publish_task_ids_by_index(&intent_indexes, task_id.as_deref());
        let plan_step = span.start_step(
            "plan_pull_requests",
            [perf_attr("publish_count", facts.publish_indexes.len())],
        );
        let plans = adapter.plan(
            PublishPlanInputs {
                facts: &facts,
                task_ids: &task_ids,
                intent_indexes: &intent_indexes,
                readiness: &readiness,
                request,
            },
            span,
        );
        span.finish_step(
            plan_step,
            plans.as_ref().map_or_else(
                |_| Vec::new(),
                |plans| vec![perf_attr("plan_count", plans.len())],
            ),
            plans.as_ref().err(),
        );
        let mut plans = plans?;
        let intent_positions = stack_publish_intent_plan_positions(&facts, &intent_indexes);
        let logins = {
            let reviewer_plans = reviewer_plans(&mut plans);
            reviewers::publish_reviewer_logins(&reviewer_plans, &intent_positions, request)
        };
        let display_names = adapter.reviewer_names(&plans, &logins, self.progress, span)?;
        self.progress.finish();
        check_interrupted()?;
        match reviewers::select_publish_reviewers(
            &mut reviewer_plans(&mut plans),
            &intent_positions,
            request,
            self.prompts.reviewer_selector,
            &display_names,
            span,
        ) {
            Ok(()) => {}
            Err(ReviewerSelectionError::Cancelled) => {
                return Ok(cancelled(span, "reviewer_selection"))
            }
            Err(error) => return Err(error.into()),
        }
        adapter.prepare_reviewers(&mut plans)?;
        let intent_branches = selected_branches(&plans, &intent_positions);
        let fix_intent_positions = stack_publish_intent_plan_positions(&facts, &fix_intent_indexes);
        let fix_intent_branches = selected_branches(&plans, &fix_intent_positions);
        let confirmation_positions =
            stack_publish_intent_plan_positions(&facts, &confirmation_indexes);
        let selected = span.measure(
            "confirm_pull_requests",
            [
                perf_attr("plan_count", plans.len()),
                perf_attr("intent_plan_count", confirmation_positions.len()),
            ],
            || {
                confirm_stack_publish_plans(
                    plans,
                    &confirmation_positions,
                    self.prompts,
                    self.environment.current_dir(),
                    &prepare_effects,
                    &display_names,
                )
            },
        )?;
        span.set([
            perf_attr("confirmed_plan_count", selected.plans.len()),
            perf_attr(
                "context_only_pr_count",
                selected.context_only_pull_requests.len(),
            ),
            perf_attr("skipped_plan_count", selected.skipped_count),
        ]);
        if !selected.has_approval {
            return Ok(cancelled(span, "confirm_pull_requests"));
        }

        let targets = selected
            .plans
            .iter()
            .map(|plan| {
                let details = plan.details();
                (
                    details.bookmark.branch.clone(),
                    details.target_commit_id.clone(),
                )
            })
            .collect::<Vec<_>>();
        let branches = publish_git::push_confirmed_bookmarks(
            self.target.workspace_root,
            &targets,
            self.services,
            self.progress,
            span,
        )?;
        let metadata_only = publish_git::metadata_only(
            &branches,
            selected
                .plans
                .iter()
                .all(|plan| plan.details().existing_pull_request.is_some()),
        );
        span.set([perf_attr("metadata_only", metadata_only)]);
        self.progress.status(if metadata_only {
            "Updating pull request metadata…"
        } else {
            "Publishing pull requests…"
        });
        let mut reports: Vec<A::Report> = Vec::new();
        let context_only = selected.context_only_pull_requests;
        let mut pending = context_only.clone();
        let publish_step = if metadata_only {
            "publish_pull_request_metadata_only"
        } else {
            "publish_pull_request"
        };
        for (plan, branch) in selected.plans.into_iter().zip(branches) {
            check_interrupted()?;
            let name = branch.bookmark.branch.clone();
            let event_handlers = !request.no_event_handlers && intent_branches.contains(&name);
            let report = span.measure_with_result_attrs(
                publish_step,
                [perf_attr("branch", &name)],
                || adapter.write_request(plan, branch, metadata_only, event_handlers),
                publish_report_metrics,
            );
            let report = match report {
                Ok(report) => report,
                Err(error) => {
                    span.record_error(&error);
                    return Ok(self.partial(
                        &reports,
                        &format!("Git finished, but publishing `{name}` failed: {error}"),
                    ));
                }
            };
            if let Some(base) = report.base_pull_request() {
                if !reports
                    .iter()
                    .any(|report| report.pull_request().number == base.number)
                    && !pending.iter().any(|record| record.number == base.number)
                {
                    pending.push(base.clone());
                }
            }
            pending.push(report.pull_request().clone());
            reports.push(report);
            let updated = upsert_stack_metadata_pull_requests(&pending, &metadata);
            pending.clear();
            if updated != metadata {
                if let Err(error) =
                    write_origin_stack_metadata(self.repository_root, &self.repository, &updated)
                {
                    span.record_error(&error);
                    return Ok(self.partial(
                        &reports,
                        &format!("Could not save local stack metadata: {error}"),
                    ));
                }
                metadata = updated;
            }
        }
        span.set([perf_attr("published_pr_count", reports.len())]);
        self.progress.status("Updating pull request stack…");
        let stack_update = adapter.finish(
            CompletedPublish {
                reports: &reports,
                context_only: &context_only,
                metadata: &metadata,
                request,
                fix_intent_branches: &fix_intent_branches,
            },
            span,
        );
        self.progress.finish();
        check_interrupted()?;
        match stack_update {
            Ok(update) => {
                span.set([perf_attr(
                    "stack_update_pr_count",
                    update.pull_requests.len(),
                )]);
                Ok(CommandResult::success(self.render(&reports, &update)))
            }
            Err(error) => {
                span.record_error(&error);
                Ok(self.partial(&reports, &format!("Pull requests were published, but refreshing stack descriptions failed: {error}")))
            }
        }
    }

    fn resolve_revisions(&self, revisions: &[String]) -> Result<Vec<String>, CommandError> {
        resolve_stack_publish_revisions(
            self.repository_root,
            self.target.workspace_root,
            &self.repository,
            self.services,
            revisions,
        )
    }

    fn partial(&self, reports: &[impl PublishReport], error: &str) -> CommandResult {
        self.progress.finish();
        let mut stdout = self.render(reports, &PullRequestStackPublishUpdate::default());
        stdout.push_str(error);
        stdout.push('\n');
        CommandResult::with_exit_code(stdout, 1)
    }

    fn render(
        &self,
        reports: &[impl PublishReport],
        stack_update: &PullRequestStackPublishUpdate,
    ) -> String {
        let mut stdout = String::new();
        let url = self.repository.https_url();
        for report in reports {
            stdout.push_str(&render_pull_request(
                &url,
                report.action(),
                report.pull_request(),
            ));
            if reports.len() == 1 {
                append_stack_update(&mut stdout, &url, stack_update, self.output.color);
            }
            report.append_events(&mut stdout, self.services, self.output.color);
        }
        if reports.len() != 1 {
            append_stack_update(&mut stdout, &url, stack_update, self.output.color);
        }
        stdout
    }
}

fn append_stack_update(
    output: &mut String,
    repository_url: &str,
    stack_update: &PullRequestStackPublishUpdate,
    color: bool,
) {
    if stack_update.is_empty() {
        return;
    }
    let pull_requests = stack_update
        .pull_requests
        .iter()
        .map(|pull_request| linked_pull_request_text(repository_url, pull_request))
        .collect::<Vec<_>>()
        .join(", ");
    let line = format!("Stack: refreshed stack context on {pull_requests}");
    output.push_str(&style_log_line(&line, color));
    output.push('\n');
}

fn publish_report_metrics<R: PublishReport>(result: &Result<R, CommandError>) -> Vec<PerfAttr> {
    result.as_ref().map_or_else(
        |_| Vec::new(),
        |report| {
            let request = report.pull_request();
            let mut attrs = vec![
                perf_attr("action", pull_request_action_name(report.action())),
                perf_attr("number", request.number),
                perf_attr("base", &request.base_branch),
            ];
            attrs.extend(report.additional_metrics());
            attrs
        },
    )
}

/// Plans parents before children and resolves each child's base from that same order.
pub(super) fn plan_in_stack_order<P: StackPublishPlan>(
    facts: &StackPublishFacts,
    mut plan_request: impl FnMut(
        usize,
        Option<String>,
        &BTreeMap<usize, String>,
    ) -> Result<P, CommandError>,
) -> Result<Vec<P>, CommandError> {
    let mut plans = Vec::with_capacity(facts.publish_indexes.len());
    let mut branches = BTreeMap::new();
    for &index in &facts.publish_indexes {
        check_interrupted()?;
        let base = stack_publish_base(facts, index, &branches);
        let plan = plan_request(index, base, &branches)?;
        branches.insert(index, plan.details().bookmark.branch.clone());
        plans.push(plan);
    }
    Ok(plans)
}

fn reviewer_plans(plans: &mut [impl StackPublishPlan]) -> Vec<reviewers::PublishReviewerPlan<'_>> {
    plans
        .iter_mut()
        .map(|plan| reviewers::PublishReviewerPlan::from(plan.details_mut()))
        .collect()
}

fn selected_branches(
    plans: &[impl StackPublishPlan],
    positions: &BTreeSet<usize>,
) -> BTreeSet<String> {
    positions
        .iter()
        .map(|&position| plans[position].details().bookmark.branch.clone())
        .collect()
}

fn cancelled(span: &mut PerfSpan, stage: &str) -> CommandResult {
    span.set([
        perf_attr("cancelled", true),
        perf_attr("cancel_stage", stage),
    ]);
    CommandResult::success("cancelled\n".to_owned())
}
