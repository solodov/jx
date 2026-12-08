use super::*;
use crate::{
    domain::{ComparedFork, RemoteStatusReader},
    github::GitHubStatusReader,
    repository::{ForgeInstance, ForgeRepository, LayoutProvider, GITHUB_HOST},
};
use async_trait::async_trait;

/// Collects one row for the global status view without blocking its async API workers.
pub(super) async fn production_global_remote_status_entry(
    repository: &WorkRepository,
    environment: &RuntimeEnvironment,
    token_environment: &RuntimeEnvironment,
    clients: &RemoteStatusClients,
    changed: bool,
) -> Option<GlobalStatusEntry> {
    let display_root = display_path(&repository.root, environment);
    let result = prepare_global_remote_status(repository.root.clone(), environment.clone()).await;
    let (repository_identity, result) = match result {
        Ok((context, workspace)) => {
            let repository_identity = context.origin.clone();
            let reader = clients.reader(token_environment, &context);
            let result = domain::remote_status_report(&context, workspace, &reader)
                .await
                .map_err(CommandError::from)
                .map_err(|error| error.to_string());
            (Some(repository_identity), result)
        }
        Err(error) => (None, Err(error)),
    };
    if changed
        && result
            .as_ref()
            .is_ok_and(|report| !status_report_has_changes(report))
    {
        return None;
    }

    Some(GlobalStatusEntry {
        key: Some(repository.key.clone()),
        root: repository.root.clone(),
        display_root,
        repository: repository_identity,
        result,
    })
}

async fn prepare_global_remote_status(
    root: PathBuf,
    environment: RuntimeEnvironment,
) -> Result<(RemoteStatusContext, StatusWorkspaceFacts), String> {
    tokio::task::spawn_blocking(move || {
        let result: Result<(RemoteStatusContext, StatusWorkspaceFacts), CommandError> = (|| {
            let environment = environment.with_current_dir(&root);
            let context = RemoteStatusContext::discover(&environment)?;
            let workspace = load_status_workspace_facts(&context)?;

            Ok((context, workspace))
        })(
        );

        result.map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("status worker failed: {error}"))?
}

/// Loads remote status facts from a freshly snapshotted working-copy view.
pub(super) fn load_status_workspace_facts(
    context: &RemoteStatusContext,
) -> Result<StatusWorkspaceFacts, JjError> {
    check_jj_interrupted()?;
    JjWorkspace::load_after_working_copy_snapshot(&context.workspace_root)?
        .status_facts(context.remotes.iter().map(|remote| remote.name.as_str()))
}

/// Lazily reuses hosting clients across repositories in the same command run.
#[derive(Default)]
pub(super) struct RemoteStatusClients {
    by_instance: Mutex<BTreeMap<(ForgeInstance, TokenSource), Arc<dyn RemoteStatusReader>>>,
}

impl RemoteStatusClients {
    /// Binds credentials to a reader that selects the backend for each repository.
    pub(super) fn reader<'a>(
        &'a self,
        environment: &'a RuntimeEnvironment,
        context: &'a RemoteStatusContext,
    ) -> impl RemoteStatusReader + 'a {
        RoutedStatusReader {
            clients: self,
            environment,
            github_token_source: &context.github_token_source,
        }
    }
}

struct RoutedStatusReader<'a> {
    clients: &'a RemoteStatusClients,
    environment: &'a RuntimeEnvironment,
    github_token_source: &'a TokenSource,
}

#[async_trait]
impl RemoteStatusReader for RoutedStatusReader<'_> {
    async fn compare_commits(
        &self,
        repository: &ForgeRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, WorkflowError> {
        self.client_for(&repository.instance)?
            .compare_commits(repository, base, head)
            .await
    }

    async fn compare_fork(
        &self,
        fork: &ForgeRepository,
        branch: &str,
    ) -> Result<Option<ComparedFork>, WorkflowError> {
        self.client_for(&fork.instance)?
            .compare_fork(fork, branch)
            .await
    }
}

impl RoutedStatusReader<'_> {
    /// Resolves the supported backend before reading a token, then reuses its client.
    fn client_for(
        &self,
        instance: &ForgeInstance,
    ) -> Result<Arc<dyn RemoteStatusReader>, WorkflowError> {
        let token_source = match instance.provider {
            LayoutProvider::GitHub if instance.host == GITHUB_HOST => self.github_token_source,
            LayoutProvider::GitHub | LayoutProvider::GitLab => {
                return Err(WorkflowError::UnsupportedForgeInstance {
                    host: instance.host.clone(),
                })
            }
        };
        let key = (instance.clone(), token_source.clone());
        let mut clients = self
            .clients
            .by_instance
            .lock()
            .expect("remote-status client cache");
        if let Some(client) = clients.get(&key) {
            return Ok(Arc::clone(client));
        }
        // Only github.com passed the instance check above.
        let client: Arc<dyn RemoteStatusReader> = Arc::new(GitHubStatusReader(
            OctocrabGitHubClient::from_token_source(token_source, self.environment)?,
        ));
        clients.insert(key, Arc::clone(&client));
        Ok(client)
    }
}

#[cfg(test)]
mod tests;
