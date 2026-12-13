use super::*;

/// A publishable trunk target and the private empty changes blocking it.
pub(super) struct SyncAdvancePlan {
    pub target: Commit,
    pub placeholders: Vec<Commit>,
    commits_above_target: usize,
}

impl JjWorkspace {
    /// Plans a publishable prefix and only the placeholders needed to reach it.
    pub(super) fn plan_sync_advance(
        &self,
        trunk: &Commit,
        current: &Commit,
    ) -> Result<SyncAdvancePlan, JjError> {
        let stack = self.linear_stack_path(trunk, current)?;
        let mut plan = SyncAdvancePlan {
            target: trunk.clone(),
            placeholders: Vec::new(),
            commits_above_target: stack.len(),
        };
        let mut dropped_before_target = 0;
        for (index, commit) in stack.iter().enumerate() {
            let undescribed = commit.description().trim().is_empty();
            if commit.has_conflict() || (undescribed && commit.id() == current.id()) {
                break;
            }
            let empty =
                pollster::block_on(commit.is_empty(self.repo.index())).map_err(|error| {
                    JjError::Backend {
                        message: error.to_string(),
                    }
                })?;
            match (empty, undescribed) {
                (false, false) => {
                    plan.target = commit.clone();
                    plan.commits_above_target = stack.len() - index - 1;
                    dropped_before_target = plan.placeholders.len();
                }
                (true, true) => {
                    // All later placeholders are descendants of the first, so its check covers them.
                    if plan.placeholders.is_empty()
                        && !self.can_prune_sync_placeholder(commit, current)?
                    {
                        break;
                    }
                    plan.placeholders.push(commit.clone());
                }
                _ => break,
            }
        }
        plan.placeholders.truncate(dropped_before_target);
        Ok(plan)
    }

    /// Checks that no descendant rewrite can escape the active stack or touch a protected ref.
    fn can_prune_sync_placeholder(
        &self,
        placeholder: &Commit,
        current: &Commit,
    ) -> Result<bool, JjError> {
        let view = self.repo.view();
        let refs = view
            .local_bookmarks()
            .map(|(_, target)| target)
            .chain(view.local_tags().map(|(_, target)| target))
            .chain(
                view.all_remote_bookmarks()
                    .map(|(_, remote_ref)| &remote_ref.target),
            )
            .chain(
                view.all_remote_tags()
                    .map(|(_, remote_ref)| &remote_ref.target),
            )
            .chain(view.git_refs().values());
        let other_workspaces = view
            .wc_commit_ids()
            .iter()
            .filter(|(name, _)| name.as_str() != self.workspace.workspace_name().as_str())
            .map(|(_, commit_id)| commit_id);
        let protected_heads = refs
            .flat_map(|target| target.adds().flatten())
            .chain(other_workspaces)
            .cloned()
            .collect();
        let protected = ResolvedRevsetExpression::commits(protected_heads)
            .ancestors()
            .union(&self.configured_immutable_commits()?);
        let private_stack = ResolvedRevsetExpression::commit(current.id().clone())
            .ancestors()
            .minus(&protected);
        let unsafe_descendants = ResolvedRevsetExpression::commit(placeholder.id().clone())
            .descendants()
            .minus(&private_stack);
        let evaluated = unsafe_descendants
            .evaluate(self.repo.as_ref())
            .map_err(|error| JjError::Backend {
                message: error.into_backend_error().to_string(),
            })?;
        pollster::block_on(evaluated.is_empty()).map_err(|error| JjError::Backend {
            message: error.into_backend_error().to_string(),
        })
    }
}

impl SyncAdvancePlan {
    /// Reparents descendants with unchanged trees and finds the rewritten trunk target.
    pub(super) fn remove_placeholders(
        &self,
        repo: &mut MutableRepo,
        workspace: &WorkspaceName,
    ) -> Result<Commit, JjError> {
        if self.placeholders.is_empty() {
            return Ok(self.target.clone());
        }
        for commit in &self.placeholders {
            repo.record_abandoned_commit(commit);
        }
        pollster::block_on(repo.reparent_descendants()).map_err(|error| JjError::Backend {
            message: error.to_string(),
        })?;
        let current_id =
            repo.view()
                .get_wc_commit_id(workspace)
                .ok_or_else(|| JjError::MissingWorkingCopy {
                    workspace: workspace.as_str().to_owned(),
                })?;
        let unexpected_path = || JjError::Backend {
            message: "The local stack changed unexpectedly while dropping empty changes".to_owned(),
        };
        let mut new_target = load_commit_from_repo(repo, current_id)?;
        for _ in 0..self.commits_above_target {
            let [parent] = new_target.parent_ids() else {
                return Err(unexpected_path());
            };
            new_target = load_commit_from_repo(repo, parent)?;
        }
        if new_target.change_id() != self.target.change_id()
            || new_target.tree_ids() != self.target.tree_ids()
        {
            return Err(unexpected_path());
        }
        Ok(new_target)
    }
}
