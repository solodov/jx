use super::*;

#[derive(Default)]
pub(super) struct ReviewerAccounts {
    accounts: BTreeMap<String, GitLabReviewer>,
    lookup_error: Option<GitLabError>,
}

impl ReviewerAccounts {
    /// Reuses IDs and names from existing requests before looking up other candidates.
    pub(super) fn from_plans(plans: &[MergeRequestPlan<'_>]) -> Self {
        let mut accounts = Self::default();
        accounts.extend(
            plans
                .iter()
                .filter_map(|plan| plan.existing.as_ref())
                .flat_map(|mr| mr.reviewers.iter().cloned()),
        );
        accounts
    }

    /// Loads missing candidate names in one lookup round; only a selected account needs an ID.
    pub(super) fn load_missing(
        &mut self,
        project: &str,
        logins: &[String],
        services: &dyn CommandServices,
        progress: &dyn ProgressSink,
        span: &mut PerfSpan,
    ) {
        let missing = logins
            .iter()
            .map(|login| login.to_ascii_lowercase())
            .filter(|login| !self.accounts.contains_key(login))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            progress.status("Loading reviewer names…");
            match span.measure(
                "load_reviewer_accounts",
                [perf_attr("login_count", missing.len())],
                || services.gitlab_reviewer_accounts(project, &missing),
            ) {
                Ok(accounts) => self.extend(accounts),
                Err(error) => self.lookup_error = Some(error),
            }
        }
    }

    /// Supplies names for both the input spelling and the spelling reported by GitLab.
    pub(super) fn display_names(&self, logins: &[String]) -> BTreeMap<String, String> {
        let actual_names = self
            .accounts
            .values()
            .filter_map(|reviewer| Some((reviewer.username.clone(), reviewer.name.clone()?)));
        let aliases = logins.iter().filter_map(|login| {
            let reviewer = self.accounts.get(&login.to_ascii_lowercase())?;
            Some((login.clone(), reviewer.name.clone()?))
        });
        actual_names.chain(aliases).collect()
    }

    /// Converts only chosen usernames to IDs and fails before any branch is pushed.
    pub(super) fn selected_ids(
        &self,
        project: &str,
        selected: &ReviewerSelection,
    ) -> Result<Option<Vec<u64>>, CommandError> {
        if selected.users.is_empty() {
            return Ok(None);
        }
        let ids = selected
            .users
            .iter()
            .map(|login| {
                self.accounts
                    .get(&login.to_ascii_lowercase())
                    .map(|account| account.id)
                    .ok_or_else(|| {
                        if let Some(error) = &self.lookup_error {
                            publish_error(format!(
                                "Could not resolve GitLab reviewer `{login}`: {error}"
                            ))
                        } else {
                            publish_error(format!(
                                "Could not find GitLab reviewer `{login}` in project `{project}`."
                            ))
                        }
                    })
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        Ok(Some(ids.into_iter().collect()))
    }

    fn extend(&mut self, accounts: impl IntoIterator<Item = GitLabReviewer>) {
        for account in accounts {
            self.accounts
                .insert(account.username.to_ascii_lowercase(), account);
        }
    }
}
