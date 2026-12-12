use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RetiredBookmarkPlan {
    pub(crate) branch: String,
    pub(crate) local_head: String,
    pub(crate) remote_head: String,
}

impl JjWorkspace {
    /// Selects exactly one published bookmark per selected change, without expanding the revset.
    pub(crate) fn retirement_bookmarks(
        &self,
        revisions: &[String],
        linked: &BTreeSet<&str>,
    ) -> Result<Vec<RetiredBookmarkPlan>, JjError> {
        self.ensure_git_backed()?;
        let mut plans = BTreeMap::new();
        let trunk = self.resolve_trunk_destination()?.0;
        for revision in revisions {
            let commits = self.resolve_revisions(revision, "In `jx stack close`")?;
            if commits.is_empty() {
                return Err(JjError::RevisionNotFound {
                    revision: revision.clone(),
                });
            }
            for commit in commits {
                let mut bookmarks = self.local_bookmarks_for_commit(commit.id());
                bookmarks.retain(|branch| linked.contains(branch.as_str()));
                let branch = match bookmarks.as_slice() {
                    [branch] => branch,
                    [] => return Err(JjError::MissingSyncBookmark),
                    _ => return Err(JjError::AmbiguousSyncBookmark { bookmarks }),
                };
                if branch == &trunk {
                    return Err(retirement_error(
                        branch,
                        "refusing to delete the trunk bookmark",
                    ));
                }
                let refs = self.local_and_origin_bookmark_targets(RefName::new(branch));
                let remote = refs
                    .remote_ref
                    .target
                    .as_normal()
                    .filter(|_| refs.remote_ref.is_tracked())
                    .ok_or_else(|| {
                        retirement_error(
                            branch,
                            "requires an unambiguous tracked bookmark on origin",
                        )
                    })?;
                plans.insert(
                    branch.clone(),
                    RetiredBookmarkPlan {
                        branch: branch.clone(),
                        local_head: commit.id().hex(),
                        remote_head: remote.hex(),
                    },
                );
            }
        }
        Ok(plans.into_values().collect())
    }

    /// Pushes one leased deletion, then removes the corresponding local bookmark, not its commits.
    pub(crate) fn retire_bookmark(
        &mut self,
        plan: &RetiredBookmarkPlan,
        origin_url: &str,
    ) -> Result<(), JjError> {
        let _guard = self.start_mutation()?;
        self.ensure_git_backed()?;
        let name = RefName::new(&plan.branch);
        let refs = self.local_and_origin_bookmark_targets(name);
        let remote = refs
            .remote_ref
            .target
            .as_normal()
            .filter(|id| id.hex() == plan.remote_head && refs.remote_ref.is_tracked());
        let Some(remote) = remote.cloned() else {
            return Err(retirement_error(
                &plan.branch,
                "origin bookmark moved after preview",
            ));
        };
        if refs
            .local_target
            .as_normal()
            .is_none_or(|id| id.hex() != plan.local_head)
            || !self
                .git_remotes()?
                .iter()
                .any(|remote| remote.name == ORIGIN_REMOTE_NAME && remote.url == origin_url)
        {
            return Err(retirement_error(
                &plan.branch,
                "local bookmark or origin changed after preview",
            ));
        }
        let mut tx = self.repo.start_transaction();
        let stats = super::push::push_origin_bookmark_updates(
            tx.repo_mut(),
            vec![(
                name.to_owned(),
                Diff {
                    before: Some(remote),
                    after: None,
                },
            )],
            &plan.branch,
        )?;
        if !stats.all_ok() {
            return Err(retirement_error(
                &plan.branch,
                &super::push::push_rejection_message(&stats),
            ));
        }
        tx.repo_mut()
            .set_local_bookmark_target(name, RefTarget::absent());
        export_git_refs(tx.repo_mut())?;
        self.repo = pollster::block_on(tx.commit("jx retire stack bookmark")).map_err(|error| {
            JjError::Transaction {
                message: error.to_string(),
            }
        })?;
        Ok(())
    }
}

fn retirement_error(branch: &str, message: &str) -> JjError {
    JjError::Push {
        branch: branch.to_owned(),
        message: message.to_owned(),
    }
}
