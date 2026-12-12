use super::*;
use std::time::{Duration, Instant};

mod bases;
pub(super) mod trace;
use bases::ForkRestackPlan;
use trace::{record_rebase_decision, record_rebase_result, record_root_snapshot};

impl JjWorkspace {
    /// Fetches tracked `origin` refs plus trunk, then rebases mutable stacks off trunk history.
    /// Commits whose changes are already present upstream are abandoned so remaining local work
    /// sits directly on the updated trunk.
    pub fn fetch_origin(&mut self) -> Result<FetchOutcome, JjError> {
        let mut trace = |_| {};
        self.fetch_origin_with_options_and_trace(FetchOptions::default(), &mut trace)
    }

    /// Fetches origin with explicit stack-rebase behavior.
    pub fn fetch_origin_with_options(
        &mut self,
        options: FetchOptions,
    ) -> Result<FetchOutcome, JjError> {
        let mut trace = |_| {};
        self.fetch_origin_with_options_and_trace(options, &mut trace)
    }

    /// Fetches origin while emitting fetch substeps as they complete.
    pub fn fetch_origin_with_trace(
        &mut self,
        trace: &mut dyn FnMut(FetchTraceStep),
    ) -> Result<FetchOutcome, JjError> {
        self.fetch_origin_with_options_and_trace(FetchOptions::default(), trace)
    }

    /// Fetches origin with explicit stack-rebase behavior while emitting fetch substeps.
    pub fn fetch_origin_with_options_and_trace(
        &mut self,
        options: FetchOptions,
        trace: &mut dyn FnMut(FetchTraceStep),
    ) -> Result<FetchOutcome, JjError> {
        let _guard = self.start_mutation()?;
        self.ensure_git_backed()?;

        let current_before = measure_fetch_step(
            trace,
            "current_commit",
            [
                fetch_trace_attr("workspace", self.workspace.workspace_name().as_str()),
                fetch_trace_attr("op_id_before", self.repo.op_id().hex()),
            ],
            || self.current_commit(),
            |result| match result {
                Ok(commit) => vec![
                    fetch_trace_attr("current_commit", commit.id().hex()),
                    fetch_trace_attr("current_change", commit.change_id().hex()),
                ],
                Err(_) => Vec::new(),
            },
        )?;
        let current_before_tree = current_before.tree();
        let fetch_trunk = measure_fetch_step(
            trace,
            "resolve_fetch_trunk",
            [fetch_trace_attr(
                "current_commit",
                current_before.id().hex(),
            )],
            || self.resolve_fetch_trunk(&options),
            |result| match result {
                Ok(selection) => vec![
                    fetch_trace_attr("branch", &selection.branch),
                    fetch_trace_attr("trunk_commit", selection.commit.id().hex()),
                    fetch_trace_attr("refresh_bookmark_count", selection.refresh_bookmarks.len()),
                    fetch_trace_attr(
                        "refresh_bookmarks",
                        joined_fetch_values(&selection.refresh_bookmarks),
                    ),
                ],
                Err(_) => Vec::new(),
            },
        )?;
        let immutable_expression = self.fetch_immutable_expression()?;
        let restack_plan = measure_fetch_step(
            trace,
            "collect_trunk_children",
            [
                fetch_trace_attr("branch", &fetch_trunk.branch),
                fetch_trace_attr("trunk_commit", fetch_trunk.commit.id().hex()),
            ],
            || FetchRestackPlan::collect(self.repo.as_ref(), &fetch_trunk, &immutable_expression),
            |result| match result {
                Ok(plan) => vec![fetch_trace_attr("child_count", plan.roots().len())],
                Err(_) => Vec::new(),
            },
        )?;
        for root in restack_plan.roots() {
            record_root_snapshot(self.repo.as_ref(), root, trace);
        }
        let workspace_currents_before = measure_fetch_step(
            trace,
            "collect_workspace_currents",
            Vec::new(),
            || Ok(collect_workspace_current_commits(self.repo.as_ref())),
            |result: &Result<Vec<WorkspaceCurrentCommit>, JjError>| match result {
                Ok(workspaces) => vec![fetch_trace_attr("workspace_count", workspaces.len())],
                Err(_) => Vec::new(),
            },
        )?;
        let protected_rebase_roots = measure_fetch_step(
            trace,
            "resolve_protected_rebase_roots",
            [fetch_trace_attr(
                "root_count",
                options.protected_rebase_roots.len(),
            )],
            || self.protected_rebase_root_changes(&options.protected_rebase_roots),
            |result| match result {
                Ok(roots) => vec![fetch_trace_attr("resolved_root_count", roots.len())],
                Err(_) => Vec::new(),
            },
        )?;

        let mut tx = self.repo.start_transaction();
        let import_stats = fetch_origin_refs(
            tx.repo_mut(),
            &fetch_trunk.branch,
            &fetch_trunk.refresh_bookmarks,
            fetch_trunk.fork_mirror.is_some(),
            trace,
        )?;
        let updated_trunk = measure_fetch_step(
            trace,
            "load_updated_trunk",
            [fetch_trace_attr("branch", &fetch_trunk.branch)],
            || load_origin_branch(tx.repo(), &fetch_trunk.branch),
            |result| match result {
                Ok(commit) => vec![fetch_trace_attr("updated_trunk", commit.id().hex())],
                Err(_) => Vec::new(),
            },
        )?;
        let import_abandoned_commit_ids = import_stats
            .abandoned_commits
            .iter()
            .map(|commit| commit.id().clone())
            .collect::<HashSet<_>>();
        let rebase_started = Instant::now();
        let mut fork = None;
        let rebase_result = match &restack_plan {
            FetchRestackPlan::Single(roots) => {
                pollster::block_on(rebase_trunk_child_changes_onto_updated_trunk(
                    tx.repo_mut(),
                    roots,
                    &updated_trunk,
                    &immutable_expression,
                    &protected_rebase_roots,
                    &import_abandoned_commit_ids,
                    trace,
                ))
            }
            FetchRestackPlan::Fork { mirror, plan } => pollster::block_on(plan.apply(
                tx.repo_mut(),
                &updated_trunk,
                mirror,
                &immutable_expression,
                &protected_rebase_roots,
                trace,
            ))
            .map(|(stats, summary)| {
                fork = Some(summary);
                stats
            }),
        };
        let mut rebase_attrs = vec![
            fetch_trace_attr("branch", &fetch_trunk.branch),
            fetch_trace_attr("previous_trunk", fetch_trunk.commit.id().hex()),
            fetch_trace_attr("updated_trunk", updated_trunk.id().hex()),
            fetch_trace_attr("child_count", restack_plan.roots().len()),
        ];
        rebase_attrs.extend(fetch_rebase_stats_attrs(&rebase_result));
        trace(FetchTraceStep {
            name: "rebase_trunk_children".to_owned(),
            duration_us: fetch_duration_us(rebase_started.elapsed()),
            attrs: rebase_attrs,
            error: rebase_result.as_ref().err().map(ToString::to_string),
        });
        let mut rebase_stats = rebase_result?;

        let workspace_name = self.workspace.workspace_name().to_owned();
        let repair_stats = measure_fetch_step(
            trace,
            "repair_working_copies",
            [
                fetch_trace_attr("workspace", workspace_name.as_str()),
                fetch_trace_attr("workspace_count", workspace_currents_before.len()),
                fetch_trace_attr("current_before", current_before.id().hex()),
                fetch_trace_attr("previous_trunk", fetch_trunk.commit.id().hex()),
                fetch_trace_attr("updated_trunk", updated_trunk.id().hex()),
                fetch_trace_attr(
                    "import_abandoned_commit_count",
                    import_abandoned_commit_ids.len(),
                ),
            ],
            || {
                if fork.is_some() {
                    // Fork restacks already moved the right workspaces with their stacks.
                    return Ok(WorkingCopyRepairStats::default());
                }
                pollster::block_on(repair_fetch_working_copies(
                    tx.repo_mut(),
                    &workspace_currents_before,
                    self.workspace.workspace_name(),
                    fetch_trunk.commit.id(),
                    &updated_trunk,
                    &import_abandoned_commit_ids,
                ))
            },
            |result| match result {
                Ok(stats) => vec![
                    fetch_trace_attr("current_workspace_repaired", stats.current_repaired),
                    fetch_trace_attr("repaired_workspace_count", stats.repaired_workspaces),
                    fetch_trace_attr("rebased_descendants", stats.rebased_descendants),
                ],
                Err(_) => Vec::new(),
            },
        )?;
        rebase_stats.rebased_descendants += repair_stats.rebased_descendants;
        measure_fetch_step(
            trace,
            "export_git_refs",
            Vec::new(),
            || export_git_refs(tx.repo_mut()),
            |_| Vec::new(),
        )?;
        let final_current_id = measure_fetch_step(
            trace,
            "resolve_final_current",
            [fetch_trace_attr(
                "workspace",
                self.workspace.workspace_name().as_str(),
            )],
            || {
                tx.repo()
                    .view()
                    .get_wc_commit_id(self.workspace.workspace_name())
                    .cloned()
                    .ok_or_else(|| JjError::MissingWorkingCopy {
                        workspace: self.workspace.workspace_name().as_str().to_owned(),
                    })
            },
            |result| match result {
                Ok(commit_id) => vec![fetch_trace_attr("final_current", commit_id.hex())],
                Err(_) => Vec::new(),
            },
        )?;

        let repo = measure_fetch_step(
            trace,
            "commit_transaction",
            Vec::new(),
            || {
                pollster::block_on(
                    tx.commit(format!("jx fetch {remote}", remote = ORIGIN_REMOTE_NAME)),
                )
                .map_err(|error| JjError::Transaction {
                    message: error.to_string(),
                })
            },
            |result| match result {
                Ok(repo) => vec![fetch_trace_attr("op_id", repo.op_id().hex())],
                Err(_) => Vec::new(),
            },
        )?;

        let current_repaired =
            repair_stats.current_repaired || final_current_id != *current_before.id();
        if current_repaired {
            let final_current = measure_fetch_step(
                trace,
                "load_final_current",
                [fetch_trace_attr("final_current", final_current_id.hex())],
                || load_commit_from_repo(repo.as_ref(), &final_current_id),
                |_| Vec::new(),
            )?;
            measure_fetch_step(
                trace,
                "checkout_working_copy",
                [
                    fetch_trace_attr("workspace", self.workspace.workspace_name().as_str()),
                    fetch_trace_attr("current_before", current_before.id().hex()),
                    fetch_trace_attr("final_current", final_current.id().hex()),
                    fetch_trace_attr("op_id", repo.op_id().hex()),
                ],
                || {
                    pollster::block_on(self.workspace.check_out(
                        repo.op_id().clone(),
                        Some(&current_before_tree),
                        &final_current,
                    ))
                    .map_err(|error| JjError::WorkingCopyCheckout {
                        message: error.to_string(),
                    })
                },
                |_| Vec::new(),
            )?;
        }

        let rebased_commits = measure_fetch_step(
            trace,
            "summarize_rebased_commits",
            [fetch_trace_attr(
                "rebased_commit_count",
                rebase_stats.rebased_commits.len(),
            )],
            || {
                rebased_commit_summaries(
                    repo.as_ref(),
                    rebase_stats.rebased_commits,
                    Some(updated_trunk.id()),
                    self.workspace.workspace_name(),
                )
            },
            |result| match result {
                Ok(commits) => vec![fetch_trace_attr("rebased_commit_count", commits.len())],
                Err(_) => Vec::new(),
            },
        )?;
        self.repo = repo;

        Ok(FetchOutcome {
            branch: fetch_trunk.branch.clone(),
            trunk: Some(trunk_state_summary(fetch_trunk.branch, &updated_trunk)),
            changed_remote_bookmarks: import_stats.changed_remote_bookmarks.len(),
            changed_remote_tags: import_stats.changed_remote_tags.len(),
            abandoned_commits: import_stats.abandoned_commits.len()
                + rebase_stats.abandoned_empty_commits,
            rebased_trunk_children: rebase_stats.rebased_trunk_children,
            rebased_descendants: rebase_stats.rebased_descendants,
            skipped_trunk_children: rebase_stats.skipped_trunk_children,
            current_repaired,
            rebased_commits,
            fork,
        })
    }

    fn protected_rebase_root_changes(
        &self,
        branches: &[String],
    ) -> Result<BTreeMap<ChangeId, String>, JjError> {
        let mut roots = BTreeMap::new();
        for branch in branches {
            let bookmark = RefName::new(branch);
            let target = self.repo.view().get_local_bookmark(bookmark);
            if !target.is_resolved() {
                return Err(JjError::ConflictedBookmark {
                    branch: branch.clone(),
                });
            }
            let Some(commit_id) = target.as_normal() else {
                return Err(JjError::MissingLocalBookmark {
                    branch: branch.clone(),
                });
            };
            let commit = self.load_commit(commit_id)?;
            roots.insert(commit.change_id().clone(), branch.clone());
        }
        Ok(roots)
    }

    fn fetch_immutable_expression(&self) -> Result<Arc<ResolvedRevsetExpression>, JjError> {
        let ui = Ui::null();
        let settings = self.workspace.settings();
        let fileset_aliases_map =
            load_fileset_aliases(&ui, settings.config()).map_err(log_command_error)?;
        let revset_aliases_map =
            load_revset_aliases(&ui, settings.config()).map_err(log_command_error)?;
        let revset_extensions = Arc::new(RevsetExtensions::default());
        let path_converter = RepoPathUiConverter::Fs {
            cwd: self.workspace.workspace_root().to_path_buf(),
            base: self.workspace.workspace_root().to_path_buf(),
        };
        let workspace_context = RevsetWorkspaceContext {
            path_converter: &path_converter,
            workspace_name: self.workspace.workspace_name(),
        };
        let revset_context = revset_parse_context(
            settings,
            self.repo.as_ref(),
            &fileset_aliases_map,
            &revset_aliases_map,
            &revset_extensions,
            Some(workspace_context),
        )?;
        let expression = immutable_expression(&ui, &revset_context)?;
        let id_prefix_context = IdPrefixContext::new(revset_extensions.clone());
        let evaluator = RevsetExpressionEvaluator::new(
            self.repo.as_ref(),
            revset_extensions,
            &id_prefix_context,
            expression,
        );
        pollster::block_on(evaluator.resolve()).map_err(log_error)
    }

    /// Resolves origin trunk independently of the selected change's ancestry.
    pub(super) fn resolve_fetch_trunk(
        &self,
        options: &FetchOptions,
    ) -> Result<FetchTrunkSelection, JjError> {
        if let Some(bases) = self.detect_fork_bases()? {
            let commit = load_origin_branch(self.repo.as_ref(), &bases.default)?;
            return Ok(FetchTrunkSelection {
                branch: bases.default,
                commit,
                refresh_bookmarks: vec![bases.mirror.clone()],
                fork_mirror: Some(bases.mirror),
            });
        }
        if !options.protected_rebase_roots.is_empty() {
            let (branch, commit) = self.resolve_unanchored_origin_trunk()?;
            return Ok(FetchTrunkSelection {
                branch,
                commit,
                refresh_bookmarks: Vec::new(),
                fork_mirror: None,
            });
        }

        self.resolve_fetch_trunk_with_default_branch(|remote| {
            live_remote_default_branch(&self.repo, remote)
        })
    }

    /// Chooses cached origin trunk, using live remote HEAD only to break ambiguous branch choices.
    pub(super) fn resolve_fetch_trunk_with_default_branch(
        &self,
        live_default_branch: impl FnOnce(&str) -> Option<String>,
    ) -> Result<FetchTrunkSelection, JjError> {
        match self.resolve_unanchored_origin_trunk() {
            Ok((branch, commit)) => Ok(FetchTrunkSelection {
                branch,
                commit,
                refresh_bookmarks: Vec::new(),
                fork_mirror: None,
            }),
            Err(JjError::AmbiguousTrunk { remote, branches }) if remote == ORIGIN_REMOTE_NAME => {
                let Some(default_branch) = live_default_branch(&remote) else {
                    return Err(JjError::AmbiguousTrunk { remote, branches });
                };
                if !branches.iter().any(|branch| branch == &default_branch) {
                    return Err(JjError::AmbiguousTrunk { remote, branches });
                }

                let commit = load_origin_branch(self.repo.as_ref(), &default_branch)?;
                Ok(FetchTrunkSelection {
                    branch: default_branch,
                    commit,
                    refresh_bookmarks: branches,
                    fork_mirror: None,
                })
            }
            Err(error) => Err(error),
        }
    }
}

fn measure_fetch_step<T>(
    trace: &mut dyn FnMut(FetchTraceStep),
    name: impl Into<String>,
    attrs: impl IntoIterator<Item = FetchTraceAttr>,
    operation: impl FnOnce() -> Result<T, JjError>,
    result_attrs: impl FnOnce(&Result<T, JjError>) -> Vec<FetchTraceAttr>,
) -> Result<T, JjError> {
    let name = name.into();
    let started = Instant::now();
    let result = operation();
    let mut attrs = attrs.into_iter().collect::<Vec<_>>();
    attrs.extend(result_attrs(&result));
    trace(FetchTraceStep {
        name,
        duration_us: fetch_duration_us(started.elapsed()),
        attrs,
        error: result.as_ref().err().map(ToString::to_string),
    });
    result
}

fn fetch_rebase_stats_attrs(result: &Result<FetchRebaseStats, JjError>) -> Vec<FetchTraceAttr> {
    match result {
        Ok(stats) => vec![
            fetch_trace_attr("rebased_trunk_children", stats.rebased_trunk_children),
            fetch_trace_attr("rebased_descendants", stats.rebased_descendants),
            fetch_trace_attr("skipped_trunk_children", stats.skipped_trunk_children),
            fetch_trace_attr("abandoned_empty_commits", stats.abandoned_empty_commits),
            fetch_trace_attr("rebased_commit_count", stats.rebased_commits.len()),
        ],
        Err(_) => Vec::new(),
    }
}

fn joined_fetch_values(values: &[String]) -> String {
    const MAX_VALUES: usize = 20;
    if values.len() <= MAX_VALUES {
        return values.join(",");
    }

    format!(
        "{},…(+{})",
        values[..MAX_VALUES].join(","),
        values.len() - MAX_VALUES
    )
}

fn fetch_duration_us(duration: Duration) -> u64 {
    duration.as_micros().min(u128::from(u64::MAX)) as u64
}

/// Trunk selection plus extra refs fetch should refresh to prune stale ambiguous candidates.
pub(super) struct FetchTrunkSelection {
    pub(super) branch: String,
    pub(super) commit: Commit,
    pub(super) refresh_bookmarks: Vec<String>,
    fork_mirror: Option<String>,
}

enum FetchRestackPlan {
    Single(Vec<TrunkChildChange>),
    Fork {
        mirror: String,
        plan: ForkRestackPlan,
    },
}

impl FetchRestackPlan {
    fn collect(
        repo: &dyn jj_lib::repo::Repo,
        base: &FetchTrunkSelection,
        immutable: &Arc<ResolvedRevsetExpression>,
    ) -> Result<Self, JjError> {
        match &base.fork_mirror {
            Some(mirror) => Ok(Self::Fork {
                mirror: mirror.clone(),
                plan: ForkRestackPlan::collect(repo, &base.commit, mirror, immutable)?,
            }),
            None => {
                collect_trunk_child_changes(repo, base.commit.id(), immutable).map(Self::Single)
            }
        }
    }

    fn roots(&self) -> &[TrunkChildChange] {
        match self {
            Self::Single(roots) => roots,
            Self::Fork { plan, .. } => &plan.roots,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct TrunkChildChange {
    pub(super) commit_id: CommitId,
    pub(super) change_id: ChangeId,
}

/// Snapshots mutable stack roots off any trunk ancestor, including previously protected stacks.
pub(super) fn collect_trunk_child_changes(
    repo: &dyn jj_lib::repo::Repo,
    trunk_id: &CommitId,
    immutable_expression: &Arc<ResolvedRevsetExpression>,
) -> Result<Vec<TrunkChildChange>, JjError> {
    let trunk_history = ResolvedRevsetExpression::commit(trunk_id.clone()).ancestors();
    // Sharing jj's synthetic root alone does not make an unrelated history a trunk stack.
    let bases = if trunk_id == repo.store().root_commit_id() {
        trunk_history.clone()
    } else {
        trunk_history.minus(&ResolvedRevsetExpression::root())
    };
    let roots = bases
        .children()
        .minus(&trunk_history)
        .roots()
        .minus(immutable_expression)
        .evaluate(repo)
        .map_err(|error| JjError::Backend {
            message: error.into_backend_error().to_string(),
        })?;
    let commit_ids =
        pollster::block_on(roots.stream().try_collect::<Vec<_>>()).map_err(|error| {
            JjError::Backend {
                message: error.into_backend_error().to_string(),
            }
        })?;
    commit_ids
        .into_iter()
        .map(|commit_id| {
            let commit = load_commit_from_repo(repo, &commit_id)?;
            Ok(TrunkChildChange {
                commit_id,
                change_id: commit.change_id().clone(),
            })
        })
        .collect()
}

/// Snapshots workspace current commits before fetch import can rewrite or abandon them.
pub(super) fn collect_workspace_current_commits(
    repo: &dyn jj_lib::repo::Repo,
) -> Vec<WorkspaceCurrentCommit> {
    repo.view()
        .wc_commit_ids()
        .iter()
        .map(|(name, commit_id)| WorkspaceCurrentCommit {
            name: name.to_owned(),
            commit_id: commit_id.clone(),
        })
        .collect()
}

/// Repairs snapshotted stacks, directing children of import-abandoned roots to fetched trunk.
pub(super) async fn rebase_trunk_child_changes_onto_updated_trunk(
    mut_repo: &mut MutableRepo,
    trunk_children_before: &[TrunkChildChange],
    updated_trunk: &Commit,
    immutable_expression: &Arc<ResolvedRevsetExpression>,
    protected_rebase_roots: &BTreeMap<ChangeId, String>,
    import_abandoned_commit_ids: &HashSet<CommitId>,
    trace: &mut dyn FnMut(FetchTraceStep),
) -> Result<FetchRebaseStats, JjError> {
    // Default abandonment sends children to the root's historical parents.
    // Redirect before replay so newly exposed roots never land on stale trunk.
    for root in trunk_children_before {
        if import_abandoned_commit_ids.contains(&root.commit_id) {
            mut_repo.record_abandoned_commit_with_parents(
                root.commit_id.clone(),
                [updated_trunk.id().clone()],
            );
            record_rebase_decision(
                root,
                None,
                updated_trunk,
                "import_abandoned_onto_trunk",
                trace,
            );
        }
    }
    let mut stats = FetchRebaseStats::default();
    rebase_import_rewrites(mut_repo, immutable_expression, &mut stats, trace).await?;

    let options = fetch_rebase_options();
    for child_change in trunk_children_before {
        let Some(child) = resolve_visible_trunk_child_change(mut_repo, child_change)? else {
            record_rebase_decision(child_change, None, updated_trunk, "unresolved", trace);
            stats.skipped_trunk_children += 1;
            continue;
        };

        if child.parent_ids().contains(updated_trunk.id()) {
            record_rebase_decision(
                child_change,
                Some(&child),
                updated_trunk,
                "already_on_trunk",
                trace,
            );
            stats.skipped_trunk_children += 1;
            continue;
        }

        if is_ancestor_or_equal_in_repo(mut_repo, child.id(), updated_trunk.id())? {
            record_rebase_decision(
                child_change,
                Some(&child),
                updated_trunk,
                "landed_by_ancestry",
                trace,
            );
            rebase_landed_trunk_child_descendants(
                mut_repo,
                &child,
                updated_trunk,
                &options,
                &mut stats,
                trace,
            )
            .await?;
            stats.skipped_trunk_children += 1;
            continue;
        }

        if protected_rebase_roots.contains_key(child.change_id()) {
            record_rebase_decision(
                child_change,
                Some(&child),
                updated_trunk,
                "protected",
                trace,
            );
            stats.skipped_trunk_children += 1;
            continue;
        }

        record_rebase_decision(child_change, Some(&child), updated_trunk, "replay", trace);
        rebase_trunk_child_onto_updated_trunk(
            mut_repo,
            &child,
            updated_trunk,
            &options,
            &mut stats,
            "root",
            trace,
        )
        .await?;
    }

    rebase_fetch_descendants(
        mut_repo,
        immutable_expression,
        &options,
        &mut stats,
        "descendant",
        trace,
    )
    .await?;
    Ok(stats)
}

/// Propagates root rewrites and records the results without modifying immutable commits.
async fn rebase_fetch_descendants(
    repo: &mut MutableRepo,
    immutable: &Arc<ResolvedRevsetExpression>,
    options: &RebaseOptions,
    stats: &mut FetchRebaseStats,
    phase: &str,
    trace: &mut dyn FnMut(FetchTraceStep),
) -> Result<(), JjError> {
    if repo.has_rewrites() {
        repo.rebase_descendants_with_options(immutable, options, |old, rebased| {
            record_rebase_result(&old, &rebased, phase, options.empty, trace);
            match rebased {
                RebasedCommit::Rewritten(new) => {
                    stats
                        .rebased_commits
                        .push(rebased_commit_record(&old, &new));
                    stats.rebased_descendants += 1;
                }
                RebasedCommit::Abandoned { .. } => stats.abandoned_empty_commits += 1,
            }
        })
        .await
        .map_err(|error| JjError::Backend {
            message: error.to_string(),
        })?;
    }
    Ok(())
}

async fn rebase_landed_trunk_child_descendants(
    mut_repo: &mut MutableRepo,
    landed_child: &Commit,
    updated_trunk: &Commit,
    options: &RebaseOptions,
    stats: &mut FetchRebaseStats,
    trace: &mut dyn FnMut(FetchTraceStep),
) -> Result<(), JjError> {
    for descendant_id in collect_child_ids(mut_repo, landed_child.id())? {
        if descendant_id == *updated_trunk.id()
            || is_ancestor_or_equal_in_repo(mut_repo, &descendant_id, updated_trunk.id())?
        {
            continue;
        }

        let descendant = load_commit_from_repo(mut_repo, &descendant_id)?;
        if descendant.parent_ids().contains(updated_trunk.id()) {
            continue;
        }

        rebase_trunk_child_onto_updated_trunk(
            mut_repo,
            &descendant,
            updated_trunk,
            options,
            stats,
            "landed_descendant",
            trace,
        )
        .await?;
    }
    Ok(())
}

async fn rebase_trunk_child_onto_updated_trunk(
    mut_repo: &mut MutableRepo,
    child: &Commit,
    updated_trunk: &Commit,
    options: &RebaseOptions,
    stats: &mut FetchRebaseStats,
    phase: &str,
    trace: &mut dyn FnMut(FetchTraceStep),
) -> Result<(), JjError> {
    let rebased = rebase_commit_with_options(
        CommitRewriter::new(mut_repo, child.clone(), vec![updated_trunk.id().clone()]),
        options,
    )
    .await
    .map_err(|error| JjError::Backend {
        message: error.to_string(),
    })?;
    record_rebase_result(child, &rebased, phase, options.empty, trace);
    match rebased {
        RebasedCommit::Rewritten(rebased) => {
            stats
                .rebased_commits
                .push(rebased_commit_record(child, &rebased));
            stats.rebased_trunk_children += 1;
        }
        RebasedCommit::Abandoned { .. } => {
            stats.abandoned_empty_commits += 1;
        }
    }
    Ok(())
}

async fn rebase_import_rewrites(
    mut_repo: &mut MutableRepo,
    immutable_expression: &Arc<ResolvedRevsetExpression>,
    stats: &mut FetchRebaseStats,
    trace: &mut dyn FnMut(FetchTraceStep),
) -> Result<(), JjError> {
    if !mut_repo.has_rewrites() {
        return Ok(());
    }

    let mut rebased_descendants = 0;
    let options = RebaseOptions::default();
    mut_repo
        .rebase_descendants_with_options(immutable_expression, &options, |old, rebased| {
            record_rebase_result(&old, &rebased, "import_rewrite", options.empty, trace);
            match rebased {
                RebasedCommit::Rewritten(new) => {
                    stats
                        .rebased_commits
                        .push(rebased_commit_record(&old, &new));
                    rebased_descendants += 1;
                }
                RebasedCommit::Abandoned { .. } => {
                    stats.abandoned_empty_commits += 1;
                }
            }
        })
        .await
        .map_err(|error| JjError::Backend {
            message: error.to_string(),
        })?;
    stats.rebased_descendants += rebased_descendants;
    Ok(())
}

fn resolve_visible_trunk_child_change(
    repo: &dyn jj_lib::repo::Repo,
    child: &TrunkChildChange,
) -> Result<Option<Commit>, JjError> {
    let Some(targets) =
        pollster::block_on(repo.resolve_change_id(&child.change_id)).map_err(|error| {
            JjError::Index {
                message: error.to_string(),
            }
        })?
    else {
        return Ok(None);
    };

    let visible = targets
        .visible_with_offsets()
        .map(|(_, commit_id)| commit_id)
        .collect::<Vec<_>>();
    let commit_id = match visible.as_slice() {
        [] => return Ok(None),
        [commit_id] => *commit_id,
        commit_ids => match commit_ids
            .iter()
            .copied()
            .find(|commit_id| *commit_id == &child.commit_id)
        {
            Some(commit_id) => commit_id,
            None => return Ok(None),
        },
    };

    load_commit_from_repo(repo, commit_id).map(Some)
}

/// Moves workspace current commits forward after fetch import/rebase updates trunk.
pub(super) async fn repair_fetch_working_copies(
    mut_repo: &mut MutableRepo,
    workspaces_before: &[WorkspaceCurrentCommit],
    current_workspace_name: &WorkspaceName,
    previous_trunk_id: &CommitId,
    updated_trunk: &Commit,
    import_abandoned_commit_ids: &HashSet<CommitId>,
) -> Result<WorkingCopyRepairStats, JjError> {
    let mut stats = WorkingCopyRepairStats::default();
    for workspace_before in workspaces_before {
        let repair = repair_fetch_working_copy(
            mut_repo,
            workspace_before,
            previous_trunk_id,
            updated_trunk,
            import_abandoned_commit_ids.contains(&workspace_before.commit_id),
        )
        .await?;
        if repair.repaired {
            stats.repaired_workspaces += 1;
            if workspace_before.name.as_str() == current_workspace_name.as_str() {
                stats.current_repaired = true;
            }
        }
        stats.rebased_descendants += repair.rebased_descendants;
    }
    // `check_out()` may abandon the previous empty workspace commit. Drain that
    // rewrite mapping before the fetch transaction is committed.
    if mut_repo.has_rewrites() {
        stats.rebased_descendants +=
            mut_repo
                .rebase_descendants()
                .await
                .map_err(|error| JjError::Backend {
                    message: error.to_string(),
                })?;
    }

    Ok(stats)
}

async fn repair_fetch_working_copy(
    mut_repo: &mut MutableRepo,
    workspace_before: &WorkspaceCurrentCommit,
    previous_trunk_id: &CommitId,
    updated_trunk: &Commit,
    import_abandoned: bool,
) -> Result<SingleWorkingCopyRepairStats, JjError> {
    let previous_current_id = &workspace_before.commit_id;
    let previous_current_landed = previous_current_id != updated_trunk.id()
        && is_ancestor_or_equal_in_repo(mut_repo, previous_current_id, updated_trunk.id())?;
    if !previous_current_landed && !import_abandoned {
        return Ok(SingleWorkingCopyRepairStats::default());
    }

    let Some(current_id) = mut_repo
        .view()
        .get_wc_commit_id(&workspace_before.name)
        .cloned()
    else {
        return Ok(SingleWorkingCopyRepairStats::default());
    };
    let current = load_commit_from_repo(mut_repo, &current_id)?;

    if import_abandoned && !previous_current_landed {
        if !abandoned_workspace_replacement_needs_repair(
            mut_repo,
            &current,
            previous_trunk_id,
            updated_trunk,
        )
        .await?
        {
            return Ok(SingleWorkingCopyRepairStats::default());
        }

        mut_repo
            .check_out(workspace_before.name.clone(), updated_trunk)
            .await
            .map_err(|error| JjError::WorkingCopyCheckout {
                message: error.to_string(),
            })?;
        return Ok(SingleWorkingCopyRepairStats {
            repaired: true,
            rebased_descendants: 0,
        });
    }

    if current_id == *previous_current_id
        || previous_current_id == previous_trunk_id
        || current.id() == updated_trunk.id()
    {
        mut_repo
            .check_out(workspace_before.name.clone(), updated_trunk)
            .await
            .map_err(|error| JjError::WorkingCopyCheckout {
                message: error.to_string(),
            })?;
        return Ok(SingleWorkingCopyRepairStats {
            repaired: true,
            rebased_descendants: 0,
        });
    }

    if current.parent_ids().contains(updated_trunk.id()) {
        return Ok(SingleWorkingCopyRepairStats {
            repaired: current_id != *previous_current_id,
            rebased_descendants: 0,
        });
    }

    jj_lib::rewrite::rebase_commit(mut_repo, current, vec![updated_trunk.id().clone()])
        .await
        .map_err(|error| JjError::Backend {
            message: error.to_string(),
        })?;
    let rebased_descendants =
        mut_repo
            .rebase_descendants()
            .await
            .map_err(|error| JjError::Backend {
                message: error.to_string(),
            })?;

    Ok(SingleWorkingCopyRepairStats {
        repaired: true,
        rebased_descendants,
    })
}

/// Detects jj's empty replacement for a workspace commit abandoned during Git import.
async fn abandoned_workspace_replacement_needs_repair(
    repo: &dyn jj_lib::repo::Repo,
    current: &Commit,
    previous_trunk_id: &CommitId,
    updated_trunk: &Commit,
) -> Result<bool, JjError> {
    if current.id() == updated_trunk.id() || current.parent_ids().contains(updated_trunk.id()) {
        return Ok(false);
    }
    if current.parent_ids().len() != 1 || current.parent_ids().first() != Some(previous_trunk_id) {
        return Ok(false);
    }

    current
        .is_discardable(repo.index())
        .await
        .map_err(|error| JjError::Backend {
            message: error.to_string(),
        })
}

pub(super) fn fetch_rebase_options() -> RebaseOptions {
    RebaseOptions {
        empty: EmptyBehavior::AbandonNewlyEmpty,
        rewrite_refs: RewriteRefsOptions {
            delete_abandoned_bookmarks: false,
        },
        simplify_ancestor_merge: false,
    }
}

pub(super) fn rebased_commit_record(old: &Commit, new: &Commit) -> RebasedCommitRecord {
    RebasedCommitRecord {
        short_change_id: short_change_id(new),
        old_short_commit_id: short_commit_id(old.id()),
        new_commit_id: new.id().hex(),
        new_short_commit_id: short_commit_id(new.id()),
        description: first_description_line(new.description()).to_owned(),
        has_conflict: new.has_conflict(),
    }
}

pub(super) fn rebased_commit_summaries(
    repo: &dyn jj_lib::repo::Repo,
    records: Vec<RebasedCommitRecord>,
    trunk_id: Option<&CommitId>,
    current_workspace: &WorkspaceName,
) -> Result<Vec<RebasedCommitSummary>, JjError> {
    records
        .into_iter()
        .map(|record| {
            let commit_id = CommitId::try_from_hex(&record.new_commit_id).ok_or_else(|| {
                JjError::InvalidTargetCommitId {
                    commit_id: record.new_commit_id.clone(),
                }
            })?;
            let commit = load_commit_from_repo(repo, &commit_id)?;
            let is_empty = pollster::block_on(commit.is_empty(repo.index())).map_err(|error| {
                JjError::Backend {
                    message: error.to_string(),
                }
            })?;
            let workspace_visibility =
                commit_workspace_visibility(repo, Some(&commit_id), trunk_id, current_workspace)?;

            Ok(RebasedCommitSummary {
                short_change_id: record.short_change_id,
                old_short_commit_id: record.old_short_commit_id,
                new_short_commit_id: record.new_short_commit_id,
                description: record.description,
                has_conflict: record.has_conflict,
                is_empty,
                workspace_visibility,
            })
        })
        .collect()
}

#[derive(Debug, Default)]
pub(super) struct FetchRebaseStats {
    pub(super) rebased_trunk_children: usize,
    pub(super) rebased_descendants: usize,
    pub(super) skipped_trunk_children: usize,
    pub(super) abandoned_empty_commits: usize,
    pub(super) rebased_commits: Vec<RebasedCommitRecord>,
}

#[derive(Debug)]
pub(super) struct RebasedCommitRecord {
    pub(super) short_change_id: String,
    pub(super) old_short_commit_id: String,
    pub(super) new_commit_id: String,
    pub(super) new_short_commit_id: String,
    pub(super) description: String,
    pub(super) has_conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkspaceCurrentCommit {
    pub(super) name: WorkspaceNameBuf,
    pub(super) commit_id: CommitId,
}

#[derive(Debug, Default)]
pub(super) struct WorkingCopyRepairStats {
    pub(super) current_repaired: bool,
    pub(super) repaired_workspaces: usize,
    pub(super) rebased_descendants: usize,
}

#[derive(Debug, Default)]
struct SingleWorkingCopyRepairStats {
    repaired: bool,
    rebased_descendants: usize,
}
