use super::*;

mod placeholders;

impl JjWorkspace {
    /// Advances local trunk past publishable work, removing private empty placeholders when needed.
    pub fn advance_trunk_for_sync(&mut self) -> Result<AdvanceTrunkOutcome, JjError> {
        let _guard = self.start_mutation()?;
        self.ensure_git_backed()?;

        let current_before = self.current_commit()?;
        let (branch, trunk) = match self.detect_fork_bases()? {
            Some(bases) => {
                let trunk = load_origin_branch(self.repo.as_ref(), &bases.default)?;
                (bases.default, trunk)
            }
            None => self.resolve_unanchored_origin_trunk()?,
        };
        let bookmark = RefName::new(&branch);
        let remote_ref = self
            .repo
            .view()
            .get_remote_bookmark(bookmark.to_remote_symbol(RemoteName::new(ORIGIN_REMOTE_NAME)));
        if !remote_ref.is_tracked() {
            return Err(JjError::NonTrackingRemoteBookmark {
                branch: branch.clone(),
                remote: ORIGIN_REMOTE_NAME.to_owned(),
            });
        }

        let local_target = self.repo.view().get_local_bookmark(bookmark);
        if !local_target.is_resolved() {
            return Err(JjError::ConflictedBookmark {
                branch: branch.clone(),
            });
        }
        let Some(old_id) = local_target.as_normal().cloned() else {
            return Err(JjError::MissingLocalBookmark {
                branch: branch.clone(),
            });
        };
        if !self.is_ancestor_or_equal(trunk.id(), current_before.id())? {
            return Ok(skipped_trunk_advance(branch, &old_id, None));
        }

        let plan = match self.plan_sync_advance(&trunk, &current_before) {
            Ok(plan) => plan,
            Err(JjError::NonLinearStack { message }) => {
                return Ok(skipped_trunk_advance(branch, &old_id, Some(message)));
            }
            Err(error) => return Err(error),
        };
        if !self.is_ancestor_or_equal(&old_id, plan.target.id())? {
            return Err(JjError::TrunkBookmarkOutsideStack { branch });
        }

        let should_create_empty_child = plan.target.id() == current_before.id();
        if old_id == *plan.target.id() && !should_create_empty_child {
            return Ok(AdvanceTrunkOutcome {
                branch: branch.clone(),
                old_short_commit_id: short_commit_id(&old_id),
                new_short_commit_id: short_commit_id(plan.target.id()),
                trunk: Some(trunk_state_summary(branch, &plan.target)),
                current_updated: false,
                dropped_empty_changes: Vec::new(),
                skipped_reason: None,
            });
        }

        let workspace_name = self.workspace.workspace_name().to_owned();
        let mut tx = self.repo.start_transaction();
        let target = plan.remove_placeholders(tx.repo_mut(), &workspace_name)?;
        if !plan.placeholders.is_empty()
            && !is_ancestor_or_equal_in_repo(tx.repo(), &old_id, target.id())?
        {
            return Err(JjError::TrunkBookmarkOutsideStack { branch });
        }
        if old_id != *target.id() {
            tx.repo_mut()
                .set_local_bookmark_target(bookmark, RefTarget::normal(target.id().clone()));
        }
        if should_create_empty_child {
            pollster::block_on(tx.repo_mut().check_out(workspace_name.clone(), &target)).map_err(
                |error| JjError::WorkingCopyCheckout {
                    message: error.to_string(),
                },
            )?;
        }
        let final_current_id = tx
            .repo()
            .view()
            .get_wc_commit_id(&workspace_name)
            .cloned()
            .ok_or_else(|| JjError::MissingWorkingCopy {
                workspace: workspace_name.as_str().to_owned(),
            })?;
        let current_updated = &final_current_id != current_before.id();
        export_git_refs(tx.repo_mut())?;
        let repo = pollster::block_on(tx.commit(format!("jx sync advance {branch}"))).map_err(
            |error| JjError::Transaction {
                message: error.to_string(),
            },
        )?;

        if current_updated {
            let final_current = load_commit_from_repo(repo.as_ref(), &final_current_id)?;
            pollster::block_on(self.workspace.check_out(
                repo.op_id().clone(),
                Some(&current_before.tree()),
                &final_current,
            ))
            .map_err(|error| JjError::WorkingCopyCheckout {
                message: error.to_string(),
            })?;
        }

        self.repo = repo;
        Ok(AdvanceTrunkOutcome {
            branch: branch.clone(),
            old_short_commit_id: short_commit_id(&old_id),
            new_short_commit_id: short_commit_id(target.id()),
            trunk: Some(trunk_state_summary(branch, &target)),
            current_updated,
            dropped_empty_changes: plan.placeholders.iter().map(short_change_id).collect(),
            skipped_reason: None,
        })
    }
}

fn skipped_trunk_advance(
    branch: String,
    current_id: &CommitId,
    skipped_reason: Option<String>,
) -> AdvanceTrunkOutcome {
    let short_id = short_commit_id(current_id);
    AdvanceTrunkOutcome {
        branch,
        old_short_commit_id: short_id.clone(),
        new_short_commit_id: short_id,
        trunk: None,
        current_updated: false,
        dropped_empty_changes: Vec::new(),
        skipped_reason,
    }
}
