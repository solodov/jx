use super::*;

pub(in crate::commands::review) struct GitLabReviewSelector<'a> {
    project: Option<&'a str>,
    iid: u64,
}

/// Routes explicit GitLab selectors without matching an overlapping GitHub request number.
pub(in crate::commands::review) fn gitlab_selector(
    selector: &str,
) -> Result<Option<GitLabReviewSelector<'_>>, CommandError> {
    let selector = selector.trim();
    let target = if let Some(path) = selector.strip_prefix("https://gitlab.com/") {
        let path = path
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .trim_end_matches('/');
        path.rsplit_once("/-/merge_requests/")
            .ok_or_else(|| review_dismiss_usage_error("expected a GitLab.com merge request URL"))?
    } else if let Some((project, number)) = selector.rsplit_once('!') {
        (
            project.strip_prefix("gitlab.com/").unwrap_or(project),
            number,
        )
    } else {
        return Ok(None);
    };
    let (project, number) = target;
    let iid = number
        .parse::<u64>()
        .ok()
        .filter(|iid| *iid > 0)
        .ok_or_else(|| {
            review_dismiss_usage_error(format!("invalid merge request number `{number}`"))
        })?;
    Ok(Some(GitLabReviewSelector {
        project: (!project.is_empty()).then_some(project),
        iid,
    }))
}

/// Dismisses an incoming review locally, using fresh facts unless an offline read was requested.
pub(in crate::commands::review) fn dismiss_gitlab_review(
    target: &GitLabReviewSelector<'_>,
    until: &ReviewDismissUntil,
    cached: bool,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    progress: &dyn ProgressSink,
) -> Result<String, CommandError> {
    if *until != ReviewDismissUntil::Attention {
        return Err(review_dismiss_usage_error(
            "GitLab review dismissal does not support approval conditions",
        ));
    }
    progress.status("Loading GitLab review requests…");
    let inbox = action_inbox(environment, services, cached, false)?;
    progress.finish();
    let request = target.select(
        inbox
            .requests
            .iter()
            .map(|entry| (entry.repository.slug.as_str(), entry.status.number, entry)),
    )?;
    let dismissals =
        GitLabDismissals::open(environment, inbox.viewer.id, true)?.expect("opened for write");
    dismissals.dismiss(request)?;
    let condition = if request.unclaimed {
        "new commits or a change in reviewer assignment"
    } else if request.status.draft {
        "new commits, reassignment, or ready for review"
    } else {
        "new commits or reassignment"
    };
    Ok(format!(
        "Dismissed {} until {condition}\n",
        gitlab_request_link(&request.repository, target.iid)
    ))
}

/// Restores a locally dismissed review for the current GitLab account.
pub(in crate::commands::review) fn undismiss_gitlab_review(
    target: &GitLabReviewSelector<'_>,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
) -> Result<String, CommandError> {
    let inbox = action_inbox(environment, services, false, true)?;
    if let Some(dismissals) = GitLabDismissals::open(environment, inbox.viewer.id, false)? {
        let entries = dismissals.all()?;
        let dismissal = target.select(
            entries
                .iter()
                .map(|entry| (entry.project.as_str(), entry.iid, entry)),
        )?;
        if dismissals.remove(dismissal)? {
            let repo = RequestRepository {
                host: GITLAB_COM.to_owned(),
                slug: dismissal.project.clone(),
            };
            return Ok(format!(
                "Undismissed {}\n",
                gitlab_request_link(&repo, target.iid)
            ));
        }
    }
    Err(review_dismiss_usage_error(format!(
        "no dismissed GitLab review matched !{}",
        target.iid
    )))
}

fn action_inbox(
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
    offline: bool,
    prefer_cache: bool,
) -> Result<GitLabReviewInbox, CommandError> {
    let token = TokenSource::discover_gitlab(environment);
    let cache = GitLabInboxCache::for_token(environment, &token)?;
    let config = WorkflowConfig::discover_for_clone(environment)?;
    if offline || prefer_cache {
        if let Some(snapshot) = cache.read()? {
            let mut inbox = snapshot.inbox;
            inbox.requests.retain(|request| {
                !request.unclaimed
                    || config
                        .repo
                        .review_for_slug(&request.repository.slug)
                        .include_unassigned
                        == Some(true)
            });
            return Ok(inbox);
        }
    }
    if offline {
        return Err(review_dismiss_usage_error(
            "no cached GitLab review inbox is available; run `jx review` first",
        ));
    }
    let unassigned_projects = gitlab_unassigned_projects(&config, environment)?;
    let started_at = chrono::Utc::now().timestamp_micros();
    let inbox = services
        .gitlab_review_inbox(&unassigned_projects)
        .map_err(|error| CommandError::Check {
            message: error.to_string(),
        })?;
    let snapshot = GitLabInboxSnapshot::new(started_at, inbox);
    cache.write(&snapshot)?;
    Ok(snapshot.inbox)
}

impl GitLabReviewSelector<'_> {
    fn select<'a, T>(
        &self,
        rows: impl Iterator<Item = (&'a str, u64, &'a T)>,
    ) -> Result<&'a T, CommandError> {
        let matches = rows
            .filter(|(project, iid, _)| {
                *iid == self.iid && self.project.is_none_or(|expected| expected == *project)
            })
            .collect::<Vec<_>>();
        match matches.as_slice() {
            [(_, _, value)] => Ok(value),
            [] => Err(review_dismiss_usage_error(format!(
                "no GitLab review matched !{}",
                self.iid
            ))),
            _ => Err(review_dismiss_usage_error(format!(
                "GitLab review !{} is ambiguous; use a merge request URL or project!number",
                self.iid
            ))),
        }
    }
}

fn gitlab_request_link(repository: &RequestRepository, iid: u64) -> String {
    osc8_link(
        &repository.request_url(iid),
        &format!("{}!{iid}", repository.slug),
    )
}
