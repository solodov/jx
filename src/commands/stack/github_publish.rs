use super::*;

/// Runs stack publish with GitHub's preparation and event policy.
pub(super) fn publish(
    publisher: StackPublisher<'_>,
    request: &StackPublishRequest,
    context: &RepositoryContext,
    manager: &PullRequestStackManager<'_>,
) -> Result<CommandResult, CommandError> {
    publisher.run(
        GitHubPublish {
            context,
            manager,
            services: publisher.services,
        },
        request,
    )
}

struct GitHubPublish<'a> {
    context: &'a RepositoryContext,
    manager: &'a PullRequestStackManager<'a>,
    services: &'a dyn CommandServices,
}

impl PublishAdapter for GitHubPublish<'_> {
    type Plan = PullRequestPlan;
    type Report = PullRequestReport;

    fn prepare(
        &self,
        mut selection: StackPublishSelection,
        task_id: Option<&str>,
        request: &StackPublishRequest,
    ) -> Result<(StackPublishFacts, Vec<PullRequestEventEffect>), CommandError> {
        let publish_options = PullRequestPublishOptions {
            event_handlers: !request.no_event_handlers,
        };
        let mut prepare_effects = Vec::new();
        loop {
            let facts = self
                .services
                .stack_publish_facts(&GitSyncTarget::for_github(self.context), &selection)?;
            let facts = non_empty_stack_publish_facts(facts)?;
            let intent_indexes = stack_publish_intent_indexes(&facts, request.apply_to_stack);
            let fix_intent_indexes =
                stack_publish_fix_intent_indexes(&facts, request, &intent_indexes);
            validate_stack_publish_intent(&facts, request, &intent_indexes)?;
            validate_stack_publish_fixes(
                &facts,
                &request.fixes,
                request.fixes_attached,
                task_id,
                &fix_intent_indexes,
            )?;
            run_repo_checks(
                self.context,
                self.services,
                RepoCheckTrigger::PullRequest,
                &stack_publish_changed_files(&facts, &facts.publish_indexes),
            )?;
            let stable_selection = stable_stack_publish_selection(&selection, &facts);
            let mut rewrote = false;
            for index in &facts.publish_indexes {
                let workspace = &facts.nodes[*index].workspace;
                let prepare_report = domain::prepare_pull_request_change(
                    self.context,
                    workspace,
                    intent_indexes.contains(index).then_some(task_id).flatten(),
                    PullRequestPublishOptions {
                        event_handlers: publish_options.event_handlers
                            && intent_indexes.contains(index),
                    },
                );
                if prepare_report.changed {
                    self.services.rewrite_commit_description(
                        self.context,
                        &workspace.target_change.commit_id,
                        &prepare_report.description,
                    )?;
                    prepare_effects.extend(prepare_report.event_effects);
                    selection = stable_selection;
                    rewrote = true;
                    break;
                }
            }
            if rewrote {
                continue;
            }

            for index in &facts.publish_indexes {
                let workspace = &facts.nodes[*index].workspace;
                prepare_effects.extend(
                    domain::prepare_pull_request_change(
                        self.context,
                        workspace,
                        intent_indexes.contains(index).then_some(task_id).flatten(),
                        PullRequestPublishOptions {
                            event_handlers: publish_options.event_handlers
                                && intent_indexes.contains(index),
                        },
                    )
                    .event_effects,
                );
            }
            return Ok((facts, prepare_effects));
        }
    }

    fn plan(
        &self,
        inputs: PublishPlanInputs<'_>,
        span: &mut PerfSpan,
    ) -> Result<Vec<PullRequestPlan>, CommandError> {
        let PublishPlanInputs {
            facts,
            task_ids,
            intent_indexes,
            readiness,
            request,
        } = inputs;
        let mut plans = plan_in_stack_order(facts, |index, base, _| {
            let mut workspace = facts.nodes[index].workspace.clone();
            workspace.nearest_ancestor_bookmark = base;
            let readiness = readiness.get(&index).copied().unwrap_or_default();
            let plan_labels = if intent_indexes.contains(&index) {
                request.labels.clone()
            } else {
                Vec::new()
            };
            let step = span.start_step(
                "pull_request_plan",
                [
                    perf_attr("stack_index", workspace.stack_index),
                    perf_attr("commit", &workspace.target_change.short_commit_id),
                    perf_attr("changed_file_count", workspace.changed_files.len()),
                    perf_attr(
                        "has_stack_base",
                        workspace.nearest_ancestor_bookmark.is_some(),
                    ),
                    perf_attr("label_count", plan_labels.len()),
                    perf_attr("readiness", readiness.label()),
                ],
            );
            let result = self
                .services
                .pull_request_plan(
                    self.context,
                    workspace,
                    task_ids.get(&index).cloned(),
                    plan_labels,
                    readiness,
                )
                .map_err(CommandError::from);
            span.finish_step(
                step,
                pull_request_plan_result_attrs(&result),
                result.as_ref().err(),
            );
            result
        })?;
        add_projected_stack_context_to_existing_plans(&mut plans);
        Ok(plans)
    }

    fn reviewer_names(
        &mut self,
        _plans: &[Self::Plan],
        logins: &[String],
        progress: &dyn ProgressSink,
        span: &mut PerfSpan,
    ) -> Result<BTreeMap<String, String>, CommandError> {
        span.measure_with_result_attrs(
            "load_reviewer_names",
            [perf_attr("login_count", logins.len())],
            || {
                Ok(if logins.is_empty() {
                    BTreeMap::new()
                } else {
                    progress.status("Loading reviewer names…");
                    self.services
                        .github_user_display_names(&self.context.token_source, logins)
                })
            },
            |result| {
                result.as_ref().map_or_else(
                    |_| Vec::new(),
                    |names| vec![perf_attr("display_name_count", names.len())],
                )
            },
        )
    }

    fn write_request(
        &self,
        plan: Self::Plan,
        branch: publish_git::PublishedBranch,
        metadata_only: bool,
        event_handlers: bool,
    ) -> Result<Self::Report, CommandError> {
        if metadata_only {
            self.services.publish_pull_request_metadata_only(
                self.context,
                plan,
                branch.bookmark,
                branch.push,
            )
        } else {
            self.services.publish_pull_request(
                self.context,
                plan,
                branch.bookmark,
                branch.push,
                PullRequestPublishOptions { event_handlers },
            )
        }
        .map_err(Into::into)
    }

    fn finish(
        &self,
        completed: CompletedPublish<'_, Self::Report>,
        progress: &dyn ProgressSink,
        span: &mut PerfSpan,
    ) -> Result<PullRequestStackPublishUpdate, CommandError> {
        progress.status("Updating pull request stack…");
        let update = span.measure(
            "update_stack",
            [
                perf_attr("report_count", completed.reports.len()),
                perf_attr("context_only_pr_count", completed.context_only.len()),
            ],
            || {
                self.manager.update_after_stack_publish_with_context_only(
                    completed.reports,
                    completed.context_only,
                )
            },
        )?;
        span.measure(
            "record_work_items",
            [
                perf_attr("report_count", completed.reports.len()),
                perf_attr("fixes_count", completed.request.fixes.len()),
                perf_attr("fixes_attached", completed.request.fixes_attached),
            ],
            || {
                self.manager.record_published_work_items(
                    completed.reports,
                    &completed.request.fixes,
                    completed.request.fixes_attached,
                    completed.fix_intent_branches,
                )
            },
        )?;
        Ok(update)
    }
}

impl PublishReport for PullRequestReport {
    fn pull_request(&self) -> &PullRequestRecord {
        &self.pull_request
    }

    fn base_pull_request(&self) -> Option<&PullRequestRecord> {
        self.base_pull_request.as_ref()
    }

    fn action(&self) -> PullRequestAction {
        self.action
    }

    fn append_events(&self, output: &mut String, services: &dyn CommandServices, color: bool) {
        append_pull_request_event_effects(output, self, services, color);
    }

    fn additional_metrics(&self) -> Vec<PerfAttr> {
        vec![
            perf_attr(
                "label_count",
                self.labels.as_ref().map_or(0, |labels| labels.labels.len()),
            ),
            perf_attr("reviewer_synced", self.reviewers.is_some()),
            perf_attr("event_effect_count", self.event_effects.len()),
        ]
    }
}

fn append_pull_request_event_effects(
    output: &mut String,
    report: &PullRequestReport,
    services: &dyn CommandServices,
    color: bool,
) {
    let pull_request =
        linked_pull_request_text(&report.repository.github_url, &report.pull_request);
    for effect in &report.event_effects {
        if !pull_request_event_effect_is_default_visible(effect) {
            continue;
        }

        let summary = match &effect.kind {
            PullRequestEventEffectKind::AddLabels { labels } => added_labels_summary(labels),
            PullRequestEventEffectKind::LabelsAlreadyPresent { .. } => continue,
            PullRequestEventEffectKind::OpenPullRequest { url } => match services.open_url(url) {
                Ok(()) => format!("opened {pull_request}"),
                Err(error) => format!("could not open {pull_request}: {error}"),
            },
            PullRequestEventEffectKind::TitleAlready { .. } => continue,
            PullRequestEventEffectKind::UpdatedTitle { .. } => {
                "added task ID to the title".to_owned()
            }
        };
        let line = format!(
            "Event[{}]: {summary}",
            pull_request_event_display_name(effect)
        );
        output.push_str(&style_log_line(&line, color));
        output.push('\n');
    }
}
