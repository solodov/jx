use super::*;
use crate::{jj::RetiredBookmarkPlan, repository::PrActionKey};
use std::fmt::Write as _;

/// Validates the entire close plan before asking for confirmation or changing a request.
pub(super) fn run(
    request: StackCloseRequest,
    local: &LocalRepositoryContext,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
) -> Result<CommandResult, CommandError> {
    let (repository, origin_url) = origin(local)?;
    let metadata = saved_stack(local, &repository)?;
    let revisions = if request.revisions.is_empty() {
        vec!["@".to_owned()]
    } else {
        request.revisions
    };
    let revisions = resolve_stack_publish_revisions(
        &local.repository_root,
        &local.workspace_root,
        &repository,
        services,
        &revisions,
    )?;
    let mut by_branch = BTreeMap::new();
    for node in &metadata.nodes {
        if let Some(number) = node.pull_request {
            if by_branch.insert(node.branch.as_str(), number).is_some() {
                return Err(close_error(format!(
                    "Multiple saved requests use `{}`.",
                    node.branch
                )));
            }
        }
    }
    let bookmarks = JjWorkspace::load(&local.workspace_root)?
        .retirement_bookmarks(&revisions, &by_branch.keys().copied().collect())?;
    if request.expected_url.is_some() && bookmarks.len() != 1 {
        return Err(close_error(
            "--expect-request requires one exact selected change.",
        ));
    }
    let mut plans = Vec::new();
    for bookmark in bookmarks {
        let key = PrActionKey {
            number: by_branch[bookmark.branch.as_str()],
            repository: repository.clone(),
        };
        if request
            .expected_url
            .as_ref()
            .is_some_and(|url| !repository.matches_request_url(key.number, url))
        {
            return Err(close_error(
                "The selected change no longer maps to the dashboard request.",
            ));
        }
        check_target(services, local, &key, &bookmark)?;
        plans.push((key, bookmark));
    }
    if !request.yes {
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err(close_error(
                "Use --yes to confirm stack closure without an interactive terminal.",
            ));
        }
        for (key, bookmark) in &plans {
            eprintln!(
                "Close {} and delete `{}` locally and on origin{}",
                repository.request_url(key.number),
                bookmark.branch,
                if request.dismiss {
                    "; dismiss the closed row"
                } else {
                    ""
                }
            );
        }
        if !confirm_terminal_publication("Proceed with closing these requests?")? {
            return Ok(CommandResult::success("cancelled\n".to_owned()));
        }
    }

    let run = Execution {
        services,
        local,
        environment,
        origin_url,
        dismiss: request.dismiss,
    };
    let mut stdout = String::new();
    for (key, bookmark) in plans {
        if let Err(error) = run.execute(&key, &bookmark, &mut stdout) {
            let _ = writeln!(stdout, "{}: {error}", repository.request_url(key.number));
            return Ok(CommandResult::with_exit_code(stdout, 1));
        }
    }
    Ok(CommandResult::success(stdout))
}

struct Execution<'a> {
    services: &'a dyn CommandServices,
    local: &'a LocalRepositoryContext,
    environment: &'a RuntimeEnvironment,
    origin_url: &'a str,
    dismiss: bool,
}

impl Execution<'_> {
    fn execute(
        &self,
        key: &PrActionKey,
        bookmark: &RetiredBookmarkPlan,
        stdout: &mut String,
    ) -> Result<(), CommandError> {
        check_interrupted()?;
        let closed = check_target(self.services, self.local, key, bookmark)?;
        if !closed && !self.services.close_stack_request(self.local, key)? {
            return Err(close_error(
                "The host did not confirm closure. No bookmarks were deleted.",
            ));
        }
        let _ = writeln!(stdout, "Closed {}", key.repository.request_url(key.number));
        JjWorkspace::load(&self.local.workspace_root)
            .and_then(|mut workspace| workspace.retire_bookmark(bookmark, self.origin_url))
            .map_err(|error| {
                close_error(format!(
                    "Request is closed, but bookmark cleanup did not finish: {error}"
                ))
            })?;
        let _ = writeln!(
            stdout,
            "Deleted `{}` locally and on origin",
            bookmark.branch
        );
        if self.dismiss {
            dismissals::set(self.environment, key, true).map_err(|error| {
                close_error(format!("Request is closed, but dismissal failed: {error}"))
            })?;
            stdout.push_str("Dismissed from stack status\n");
        }
        Ok(())
    }
}

fn check_target(
    services: &dyn CommandServices,
    local: &LocalRepositoryContext,
    key: &PrActionKey,
    bookmark: &RetiredBookmarkPlan,
) -> Result<bool, CommandError> {
    let target = services.stack_retirement_target(local, key, true)?;
    target
        .check(&bookmark.branch, &bookmark.remote_head)
        .map_err(close_error)?;
    if services.local_bookmark_commit_id(&local.workspace_root, &bookmark.branch)?
        != bookmark.local_head
    {
        return Err(close_error("Local bookmark moved after preview."));
    }
    Ok(target.closed)
}

/// Changes only the visibility of a saved request on the current origin.
pub(super) fn set_dismissed(
    url: &str,
    hide: bool,
    local: &LocalRepositoryContext,
    environment: &RuntimeEnvironment,
    services: &dyn CommandServices,
) -> Result<CommandResult, CommandError> {
    let (repository, _) = origin(local)?;
    let number = url
        .rsplit('/')
        .next()
        .and_then(|value| value.parse().ok())
        .filter(|&number| number > 0 && repository.matches_request_url(number, url))
        .ok_or_else(|| {
            close_error(format!(
                "Expected a request URL on {}.",
                repository.https_url()
            ))
        })?;
    let key = PrActionKey { repository, number };
    if hide {
        let saved = saved_stack(local, &key.repository)?;
        if !saved
            .nodes
            .iter()
            .any(|node| node.pull_request == Some(number))
        {
            return Err(close_error("This request is not in the saved stack."));
        }
        let live = services.stack_retirement_target(local, &key, false)?;
        if !live.closed && !live.merged {
            return Err(close_error(
                "Only closed or merged requests can be dismissed.",
            ));
        }
    }
    dismissals::set(environment, &key, hide)?;
    Ok(CommandResult::success(format!(
        "{} {url}\n",
        if hide { "Dismissed" } else { "Undismissed" }
    )))
}

fn origin(local: &LocalRepositoryContext) -> Result<(RequestRepository, &str), CommandError> {
    let origin = local
        .resolved_origin()?
        .ok_or(RepositoryError::MissingOrigin)?;
    if origin.repository.host != "github.com" && !origin.repository.supports_gitlab_api() {
        return Err(close_error(
            "Stack retirement supports github.com and gitlab.com origins.",
        ));
    }
    Ok(((&origin.repository).into(), origin.remote_url))
}

fn saved_stack(
    local: &LocalRepositoryContext,
    repository: &RequestRepository,
) -> Result<StackMetadata, CommandError> {
    Ok(read_origin_stack_metadata(
        &local.repository_root,
        repository,
        StackMetadataTrust::Verified,
    )?)
}

fn close_error(message: impl Into<String>) -> CommandError {
    CommandError::Check {
        message: message.into(),
    }
}
