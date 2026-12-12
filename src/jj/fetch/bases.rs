use super::*;

const UPSTREAM_REMOTE: &str = "upstream";

/// Branch names for a fork whose default branch is separate from its upstream mirror.
pub(in crate::jj) struct ForkBases {
    pub default: String,
    pub mirror: String,
}

impl JjWorkspace {
    /// Detects a split fork from the cached upstream base and the advertised origin default.
    pub(in crate::jj) fn detect_fork_bases(&self) -> Result<Option<ForkBases>, JjError> {
        let view = self.repo.view();
        let candidates = view
            .remote_bookmarks(RemoteName::new(UPSTREAM_REMOTE))
            .filter_map(|(name, remote_ref)| {
                remote_ref.target.as_normal().map(|id| TrunkCandidate {
                    branch: name.as_str().to_owned(),
                    commit_id: id.clone(),
                })
            })
            .collect();
        let Ok(upstream_base) =
            select_trunk_candidate_with_hint(UPSTREAM_REMOTE, candidates, Vec::new(), None)
        else {
            return Ok(None);
        };
        let mirror = upstream_base.branch;
        let bookmark = RefName::new(&mirror);
        let has_origin_counterpart = view
            .get_remote_bookmark(bookmark.to_remote_symbol(RemoteName::new(ORIGIN_REMOTE_NAME)))
            .target
            .is_present()
            || view.get_local_bookmark(bookmark).is_present();
        if !has_origin_counterpart {
            return Ok(None);
        }

        // Do not guess from the branch name or the current checkout when we have both remotes.
        let default = live_remote_default_branch(&self.repo, ORIGIN_REMOTE_NAME)
            .ok_or(JjError::SyncOriginDefaultUnknown)?;
        Ok((default != mirror).then_some(ForkBases { default, mirror }))
    }
}

/// Snapshots stack roots and their home branches before fetch changes either bookmark.
pub(super) struct ForkRestackPlan {
    tips: [Commit; 2],
    pub roots: Vec<TrunkChildChange>,
}

impl ForkRestackPlan {
    pub(super) fn collect(
        repo: &dyn jj_lib::repo::Repo,
        default: &Commit,
        mirror_name: &str,
        immutable: &Arc<ResolvedRevsetExpression>,
    ) -> Result<Self, JjError> {
        let mirror = load_origin_branch(repo, mirror_name)?;
        let published = published_history([default, &mirror]);
        let protected = immutable.union(&published);
        let mut roots = collect_trunk_child_changes(repo, default.id(), &protected)?;
        let mut seen: HashSet<_> = roots.iter().map(|root| root.commit_id.clone()).collect();
        roots.extend(
            collect_trunk_child_changes(repo, mirror.id(), &protected)?
                .into_iter()
                .filter(|root| seen.insert(root.commit_id.clone())),
        );
        Ok(Self {
            tips: [default.clone(), mirror],
            roots,
        })
    }

    /// Replays work onto its original branch only if that branch fast-forwarded.
    pub(super) async fn apply(
        &self,
        repo: &mut MutableRepo,
        default: &Commit,
        mirror_name: &str,
        immutable: &Arc<ResolvedRevsetExpression>,
        protected_roots: &BTreeMap<ChangeId, String>,
        trace: &mut dyn FnMut(FetchTraceStep),
    ) -> Result<(FetchRebaseStats, ForkFetchSummary), JjError> {
        let mirror = load_origin_branch(repo, mirror_name)?;
        let updated = [default, &mirror];
        let mut summary = ForkFetchSummary {
            mirror: mirror_name.to_owned(),
            skipped: Vec::new(),
        };
        let mut stats = FetchRebaseStats::default();
        if self.tips.iter().zip(updated).all(|(old, new)| old == new) {
            return Ok((stats, summary));
        }

        let published = published_history(updated);
        let immutable = immutable
            .union(&published_history(self.tips.each_ref()))
            .union(&published);
        let options = fetch_rebase_options();
        let mut moved = HashSet::new();
        for root in &self.roots {
            let child = load_commit_from_repo(repo, &root.commit_id)?;
            if protected_roots.contains_key(child.change_id()) {
                continue;
            }
            let landed = [
                is_ancestor_or_equal_in_repo(repo, child.id(), default.id())?,
                is_ancestor_or_equal_in_repo(repo, child.id(), mirror.id())?,
            ];
            let Some(base) = self.base_of(repo, &child)? else {
                if !landed.contains(&true) {
                    summary.skipped.push(format!(
                        "{}: cannot tell which published branch this stack follows",
                        short_commit_id(child.id())
                    ));
                    stats.skipped_trunk_children += 1;
                }
                continue;
            };
            let (old, new) = (&self.tips[base], updated[base]);
            if old.id() == new.id() {
                continue;
            }
            if !is_ancestor_or_equal_in_repo(repo, old.id(), new.id())? {
                summary.skipped.push(format!(
                    "{}: its published base did not fast-forward ({} to {})",
                    short_commit_id(child.id()),
                    short_commit_id(old.id()),
                    short_commit_id(new.id())
                ));
                stats.skipped_trunk_children += 1;
                continue;
            }

            let roots_to_move = if landed[base] {
                collect_fork_followups(repo, &child, new, &immutable)?
            } else if landed.contains(&true) {
                continue;
            } else {
                vec![(root.clone(), child)]
            };
            for (root, child) in roots_to_move {
                if protected_roots.contains_key(child.change_id())
                    || !moved.insert(root.commit_id.clone())
                {
                    continue;
                }
                record_rebase_decision(&root, Some(&child), new, "replay", trace);
                rebase_trunk_child_onto_updated_trunk(
                    repo, &child, new, &options, &mut stats, "root", trace,
                )
                .await?;
            }
        }
        rebase_fetch_descendants(repo, &immutable, &options, &mut stats, "descendant", trace)
            .await?;
        Ok((stats, summary))
    }

    fn base_of(
        &self,
        repo: &dyn jj_lib::repo::Repo,
        child: &Commit,
    ) -> Result<Option<usize>, JjError> {
        let [parent] = child.parent_ids() else {
            return Ok(None);
        };
        let [default, mirror] = &self.tips;
        match (parent == default.id(), parent == mirror.id()) {
            (true, false) => return Ok(Some(0)),
            (false, true) => return Ok(Some(1)),
            (true, true) => return Ok(None),
            (false, false) => {}
        }
        // A historical parent shared by both histories does not identify a branch.
        match (
            is_ancestor_or_equal_in_repo(repo, parent, default.id())?,
            is_ancestor_or_equal_in_repo(repo, parent, mirror.id())?,
        ) {
            (true, false) => Ok(Some(0)),
            (false, true) => Ok(Some(1)),
            _ => Ok(None),
        }
    }
}

/// Finds still-local roots beyond the part of a stack that landed on its own base.
fn collect_fork_followups(
    repo: &dyn jj_lib::repo::Repo,
    landed: &Commit,
    updated: &Commit,
    immutable: &Arc<ResolvedRevsetExpression>,
) -> Result<Vec<(TrunkChildChange, Commit)>, JjError> {
    let mut followups = Vec::new();
    for root in collect_trunk_child_changes(repo, updated.id(), immutable)? {
        let child = load_commit_from_repo(repo, &root.commit_id)?;
        if let [parent] = child.parent_ids() {
            if parent != updated.id() && is_ancestor_or_equal_in_repo(repo, landed.id(), parent)? {
                followups.push((root, child));
            }
        }
    }
    Ok(followups)
}

fn published_history(tips: [&Commit; 2]) -> Arc<ResolvedRevsetExpression> {
    ResolvedRevsetExpression::commits(tips.map(|tip| tip.id().clone()).to_vec()).ancestors()
}
