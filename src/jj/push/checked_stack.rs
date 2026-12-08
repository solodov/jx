use super::*;

/// Exact local and last published remote identities for one stack branch.
pub(crate) struct StackBranchPush {
    pub branch: String,
    pub commit: String,
    pub change: String,
    pub previous: Option<String>,
    pub base_branch: String,
    pub base_commit: String,
}

impl JjWorkspace {
    /// Reads the fetched `origin` bookmark; a conflicted ref is not an absent ref.
    pub(crate) fn origin_bookmark_commit_id(
        &self,
        branch: &str,
    ) -> Result<Option<String>, JjError> {
        let remote = self
            .local_and_origin_bookmark_targets(RefName::new(branch))
            .remote_ref;
        if !remote.target.is_resolved() {
            return Err(JjError::ConflictedRemoteBookmark {
                branch: branch.to_owned(),
                remote: ORIGIN_REMOTE_NAME.to_owned(),
            });
        }
        Ok(remote.target.as_normal().map(CommitId::hex))
    }

    /// Refuses ambiguous push targets or a push destination different from fetch.
    pub(crate) fn check_stack_origin(&self, expected: &str) -> Result<(), JjError> {
        let rejected = || JjError::Push {
            branch: "origin".to_owned(),
            message: "stack publishing requires one unchanged origin URL for fetch and push"
                .to_owned(),
        };
        let repo = git::get_git_repo(self.repo.store()).map_err(|_| rejected())?;
        let configured = repo
            .try_find_remote_without_url_rewrite(ORIGIN_REMOTE_NAME)
            .transpose()
            .map_err(|_| rejected())?
            .ok_or_else(rejected)?;
        let effective = repo
            .try_find_remote(ORIGIN_REMOTE_NAME)
            .transpose()
            .map_err(|_| rejected())?
            .ok_or_else(rejected)?;
        for remote in [&configured, &effective] {
            use gix::remote::Direction::{Fetch, Push};
            let mut fetch = remote.urls(Fetch);
            let mut push = remote.urls(Push);
            if fetch.next() != push.next() || fetch.next().is_some() || push.next().is_some() {
                return Err(rejected());
            }
        }
        if configured
            .url(gix::remote::Direction::Fetch)
            .map(ToString::to_string)
            .as_deref()
            != Some(expected)
        {
            return Err(rejected());
        }
        Ok(())
    }

    /// Verifies the stack under the mutation lock, then uses the normal Git push leases.
    pub(crate) fn push_checked_stack(
        &mut self,
        origin: &str,
        branches: &[StackBranchPush],
    ) -> Result<Vec<PushOutcome>, JjError> {
        let _guard = self.start_mutation()?;
        self.check_stack_origin(origin)?;
        let planned = branches
            .iter()
            .map(|branch| (branch.branch.as_str(), branch.commit.as_str()))
            .collect::<BTreeMap<_, _>>();
        for branch in branches {
            let base_matches = match planned.get(branch.base_branch.as_str()) {
                Some(commit) => *commit == branch.base_commit,
                None => {
                    self.origin_bookmark_commit_id(&branch.base_branch)?
                        .as_deref()
                        == Some(&branch.base_commit)
                }
            };
            if !base_matches {
                return Err(unsafe_push(branch, "target bookmark moved"));
            }
            if self.local_bookmark_commit_id(&branch.branch)? != branch.commit {
                return Err(unsafe_push(branch, "local bookmark moved"));
            }
            let fetched = self.origin_bookmark_commit_id(&branch.branch)?;
            if fetched.as_deref() != Some(&branch.commit) && fetched != branch.previous {
                return Err(unsafe_push(
                    branch,
                    "origin bookmark changed since the last publish",
                ));
            }
            let mut commit = self.load_commit(&parse_id(&branch.commit)?)?;
            if commit.change_id().reverse_hex() != branch.change {
                return Err(unsafe_push(
                    branch,
                    "local bookmark is no longer on the published change",
                ));
            }
            self.check_live_commit(&commit)?;
            let base = parse_id(&branch.base_commit)?;
            if commit.id() == &base || !self.is_ancestor_or_equal(&base, commit.id())? {
                return Err(unsafe_push(
                    branch,
                    "target branch is not a strict ancestor",
                ));
            }
            while commit.id() != &base {
                if commit.has_conflict() {
                    return Err(unsafe_push(branch, "stack contains a conflicted commit"));
                }
                let [parent] = commit.parent_ids() else {
                    return Err(unsafe_push(branch, "stack has a merge commit"));
                };
                commit = self.load_commit(parent)?;
            }
        }
        let names = branches
            .iter()
            .map(|branch| branch.branch.clone())
            .collect::<Vec<_>>();
        Ok(self.push_loaded_bookmarks(&names)?.outcomes)
    }
}

fn parse_id(id: &str) -> Result<CommitId, JjError> {
    CommitId::try_from_hex(id).ok_or_else(|| JjError::InvalidTargetCommitId {
        commit_id: id.to_owned(),
    })
}

fn unsafe_push(branch: &StackBranchPush, message: &str) -> JjError {
    JjError::Push {
        branch: branch.branch.clone(),
        message: message.to_owned(),
    }
}
