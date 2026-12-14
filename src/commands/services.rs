use super::*;
use crate::github::{
    AuthenticatedUser, AuthoredPullRequestInventory, CommitComparison, ComparisonStatus,
    GitHubError, LabelApplyResult, PullRequestCheck, PullRequestCheckStatus, PullRequestCreate,
    PullRequestStatusRecord, PullRequestUpdate, PullRequestUpdateSummary, RepositoryAccess,
    RepositoryFork, ReviewerSyncResult, PULL_REQUEST_STATUS_BATCH_SIZE,
};
use crate::{
    gitlab::{
        GitLabClient, GitLabError, GitLabMergeRequest, GitLabMergeRequestCreate,
        GitLabMergeRequests, GitLabPublishAction, GitLabReviewer,
    },
    jj::LogTimings,
};
use chrono::Utc;
use futures::{stream, StreamExt};
use std::future::Future;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod authored_pull_requests;
use authored_pull_requests::AuthoredPullRequestDiscovery;
mod pull_requests;
#[cfg(test)]
use pull_requests::review_timestamp_unix;
pub(super) use pull_requests::{
    load_cached_pull_requests, LoadedRepositoryPullRequests, PullRequestLoadSource,
};
use pull_requests::{PullRequestFetchBudget, PullRequestService};
mod open_stack_requests;
mod sync_trace;
use sync_trace::{pull_request_fact_attrs, pull_request_update_attrs, record_skipped_pushes};

pub(super) struct StackStatusFetches {
    pub(super) statuses: Vec<PullRequestStatusRecord>,
    pub(super) trunk: Option<RemoteStatusReport>,
    pub(super) fetch_github_status_us: u64,
    pub(super) fetch_trunk_status_us: Option<u64>,
}

pub(super) trait CommandServices {
    /// Reads feedback for one published commit through the resolved origin's forge.
    fn request_feedback(
        &self,
        local: &LocalRepositoryContext,
        origin: &ResolvedOrigin<'_>,
        sha: &str,
    ) -> Result<domain::RequestFeedback, CommandError>;

    /// Renders the workspace log, retaining local phase timings even if rendering fails.
    fn workspace_log(
        &self,
        annotations: &[LogBookmarkAnnotation],
        timings: &mut LogTimings,
    ) -> Result<String, JjError>;

    /// Shows the current jj diff, optionally constraining it to non-test files.
    fn current_diff(&self, current_dir: &Path, options: &DiffOptions) -> Result<String, JjError>;

    /// Moves to the previous commit in the active chain and renders the new position.
    fn previous_commit_log(&self, current_dir: &Path) -> Result<String, JjError>;

    /// Moves to the next commit in the active chain and renders the new position.
    fn next_commit_log(&self, current_dir: &Path) -> Result<String, JjError>;

    /// Clones a Git repository through jj into the resolved layout destination.
    fn clone_repository(&self, current_dir: &Path, plan: &ClonePlan) -> Result<(), JjError>;

    /// Initializes a layout-resolved directory as a Git-backed jj repository.
    fn init_repository(&self, current_dir: &Path) -> Result<(), JjError>;

    /// Adds a jj workspace at the resolved hidden layout destination.
    fn add_workspace(
        &self,
        current_dir: &Path,
        options: &WorkspaceAddOptions,
    ) -> Result<(), JjError>;

    /// Lists jj workspaces with root paths and current-workspace state.
    fn workspace_entries(&self, current_dir: &Path) -> Result<Vec<WorkspaceEntry>, JjError>;

    /// Returns the current workspace without resolving sibling workspace paths.
    fn current_workspace_entry(&self, current_dir: &Path) -> Result<WorkspaceEntry, JjError>;

    /// Forgets a jj workspace and deletes its managed directory.
    fn remove_workspace(
        &self,
        current_dir: &Path,
        options: &WorkspaceRemoveOptions,
    ) -> Result<(), JjError>;

    /// Selects the local commit that should seed a newly created remote repository.
    fn initial_publish_target(
        &self,
        workspace_root: &Path,
    ) -> Result<InitialPublishTarget, JjError>;

    /// Rewrites a fresh undescribed initial commit before GitHub repository bootstrap.
    fn prepare_initial_publish_target(
        &self,
        workspace_root: &Path,
        target: &InitialPublishTarget,
    ) -> Result<InitialPublishTarget, JjError>;

    /// Creates a private GitHub repository for missing-origin bootstrap.
    fn create_repository(
        &self,
        context: &LocalRepositoryContext,
        repository: &GitHubRepository,
    ) -> Result<RepositoryCreation, WorkflowError>;

    /// Adds origin/main locally and pushes the initial branch after GitHub creation.
    fn bootstrap_origin_main(
        &self,
        workspace_root: &Path,
        remote_url: &str,
        target: &InitialPublishTarget,
    ) -> Result<BootstrapPushOutcome, JjError>;

    /// Loads workspace status headers and commit content for the selected revision.
    fn workspace_status(
        &self,
        current_dir: &Path,
        revision: Option<&str>,
        color: bool,
    ) -> Result<WorkspaceStatus, JjError>;

    /// Rewrites a selected commit description and returns the replacement commit id.
    fn rewrite_commit_description(
        &self,
        context: &RepositoryContext,
        target_commit_id: &str,
        description: &str,
    ) -> Result<CommitDescriptionRewrite, JjError>;

    /// Snapshots pending disk changes and returns the current working-copy commit id.
    fn working_copy_snapshot(&self, workspace_root: &Path) -> Result<WorkingCopySnapshot, JjError>;

    /// Runs a configured check command from the repository root with combined captured output.
    fn run_check_command(
        &self,
        workspace_root: &Path,
        check: &RepoCheckConfig,
    ) -> io::Result<CheckCommandOutput>;

    /// Runs a configured lifecycle hook from the target workspace root with combined captured output.
    fn run_hook_command(
        &self,
        workspace_root: &Path,
        hook: &RepoHook,
    ) -> io::Result<HookCommandOutput>;

    /// Loads jj facts for the working copy or an explicitly selected revision.
    fn workspace_facts(
        &self,
        target: &GitSyncTarget<'_>,
        revision: Option<&str>,
    ) -> Result<WorkspaceFacts, JjError>;

    /// Loads push planning facts, allowing existing local bookmarks before origin trunk exists.
    fn push_workspace_facts(
        &self,
        context: &RepositoryContext,
        revision: Option<&str>,
    ) -> Result<WorkspaceFacts, JjError>;

    /// Runs non-mutating local and GitHub readiness checks.
    fn check_readiness(
        &self,
        context: &RepositoryContext,
        workspace: WorkspaceFacts,
    ) -> Result<CheckReport, WorkflowError>;

    /// Loads local cached trunk facts for every configured GitHub remote.
    fn status_workspace_facts(
        &self,
        context: &RepositoryContext,
    ) -> Result<StatusWorkspaceFacts, JjError>;

    /// Loads cached origin branches that bulk sync needs to check for incoming changes.
    fn global_sync_status_workspace_facts(
        &self,
        context: &RepositoryContext,
    ) -> Result<StatusWorkspaceFacts, JjError> {
        self.status_workspace_facts(context)
    }

    /// Loads trunk facts for stack-status freshness checks.
    fn stack_trunk_status_workspace_facts(
        &self,
        context: &RepositoryContext,
    ) -> Result<StatusWorkspaceFacts, JjError> {
        self.status_workspace_facts(context)
    }

    /// Compares local cached remote-trunk state with live GitHub remotes.
    fn status_report(
        &self,
        context: &RepositoryContext,
        workspace: StatusWorkspaceFacts,
    ) -> Result<StatusReport, WorkflowError>;

    /// Checks origin trunk freshness cheaply for stack status without exact GitHub commit counts.
    fn stack_trunk_status_report(
        &self,
        context: &RepositoryContext,
        workspace: StatusWorkspaceFacts,
    ) -> Result<RemoteStatusReport, WorkflowError>;

    /// Builds the full `remote-status` report for the resolved checkout.
    fn remote_status_report(
        &self,
        target: &RemoteStatusTarget,
    ) -> Result<StatusReport, CommandError> {
        let RemoteStatusTarget::GitHub(context) = target else {
            return Err(CommandError::Check {
                message: "GitLab remote status is unavailable".to_owned(),
            });
        };
        let facts = self.status_workspace_facts(context)?;
        Ok(self.status_report(context, facts)?)
    }

    /// Returns source repository metadata when origin is a GitHub fork.
    fn repository_fork(
        &self,
        context: &RepositoryContext,
    ) -> Result<Option<RepositoryFork>, WorkflowError>;

    /// Ensures a Git remote exists and points at the expected target.
    fn ensure_git_remote(
        &self,
        context: &RepositoryContext,
        remote: &str,
        expected_url: &str,
        fix: bool,
        setup: bool,
    ) -> Result<GitRemoteUpdate, JjError>;

    /// Fetches one configured Git remote without stack-rebase side effects.
    fn fetch_remote(&self, context: &RepositoryContext, remote: &str) -> Result<(), JjError>;

    /// Plans the local branch move needed for a fork sync.
    fn fork_sync_branch_plan(
        &self,
        context: &RepositoryContext,
        branch: &str,
        upstream_remote: &str,
        upstream_branch: &str,
    ) -> Result<ForkSyncBranchPlan, JjError>;

    /// Applies a previously planned local fork branch move.
    fn apply_fork_sync_branch_plan(
        &self,
        context: &RepositoryContext,
        plan: &ForkSyncBranchPlan,
    ) -> Result<ForkSyncBranchOutcome, JjError>;

    /// Returns whether the current token can push to the fixed origin repository.
    fn origin_can_push(&self, context: &RepositoryContext) -> Result<bool, WorkflowError>;

    /// Returns the authenticated GitHub login used for authored PR filters.
    fn authenticated_login(&self, token_source: &TokenSource) -> Result<String, WorkflowError>;

    /// Lists local bookmark heads that can have associated pull requests.
    fn pull_request_bookmarks(&self, context: &RepositoryContext) -> Result<Vec<String>, JjError>;

    /// Lists PR bookmark heads for the selected change, commit selector, or exact local bookmark.
    fn pull_request_candidate_bookmarks(
        &self,
        workspace_root: &Path,
        selector: Option<&str>,
    ) -> Result<Vec<String>, JjError>;

    /// Finds an open pull request by same-repository bookmark head and author.
    fn find_authored_open_pull_request_for_head(
        &self,
        context: &RepositoryContext,
        branch: &str,
        author: &str,
    ) -> Result<Option<PullRequestRecord>, WorkflowError>;

    /// Finds open pull requests authored by a user in the fixed-origin repository.
    fn authored_open_pull_requests(
        &self,
        context: &RepositoryContext,
        author: &str,
    ) -> Result<Vec<PullRequestRecord>, WorkflowError>;

    /// Finds the most recent GitHub pull request for a same-repository bookmark head.
    fn find_pull_request_for_head(
        &self,
        context: &RepositoryContext,
        branch: &str,
    ) -> Result<Option<PullRequestRecord>, WorkflowError>;

    /// Finds a GitHub pull request by durable repository-local PR number.
    fn find_pull_request_by_number(
        &self,
        context: &RepositoryContext,
        number: u64,
    ) -> Result<Option<PullRequestRecord>, WorkflowError>;

    /// Finds several GitHub pull requests by durable repository-local PR number.
    fn find_pull_requests_by_numbers(
        &self,
        context: &RepositoryContext,
        numbers: &[u64],
    ) -> Result<Vec<PullRequestRecord>, WorkflowError> {
        let mut pull_requests = Vec::new();
        for number in unique_pull_request_numbers(numbers) {
            if let Some(pull_request) = self.find_pull_request_by_number(context, number)? {
                pull_requests.push(pull_request);
            }
        }
        Ok(pull_requests)
    }

    /// Loads batched read-only GitHub status facts for stack pull requests.
    fn pull_request_statuses(
        &self,
        context: &RepositoryContext,
        numbers: &[u64],
    ) -> Result<Vec<PullRequestStatusRecord>, WorkflowError>;

    /// Loads stack-status GitHub facts, allowing production to overlap independent requests.
    fn stack_status_fetches(
        &self,
        context: &RepositoryContext,
        numbers: &[u64],
        fetch_trunk: bool,
    ) -> Result<StackStatusFetches, CommandError> {
        let fetch_github_status_started = Instant::now();
        let statuses = if numbers.is_empty() {
            Vec::new()
        } else {
            self.pull_request_statuses(context, numbers)?
        };
        let fetch_github_status_us = duration_us(fetch_github_status_started.elapsed());

        let (trunk, fetch_trunk_status_us) = if fetch_trunk {
            let fetch_trunk_status_started = Instant::now();
            let workspace = self.stack_trunk_status_workspace_facts(context)?;
            let trunk = self.stack_trunk_status_report(context, workspace)?;
            (
                Some(trunk),
                Some(duration_us(fetch_trunk_status_started.elapsed())),
            )
        } else {
            (None, None)
        };

        Ok(StackStatusFetches {
            statuses,
            trunk,
            fetch_github_status_us,
            fetch_trunk_status_us,
        })
    }

    /// Searches open pull requests requesting review from or already reviewed by the authenticated viewer.
    fn review_requests(
        &self,
        token_source: &TokenSource,
    ) -> Result<PullRequestReviewRequests, WorkflowError>;

    /// Loads assigned GitLab reviews and unclaimed requests from the selected projects.
    fn gitlab_review_inbox(
        &self,
        unassigned_projects: &[String],
    ) -> Result<crate::gitlab::GitLabReviewInbox, GitLabError>;

    /// Searches known repositories when global review search is blocked by organization SAML enforcement.
    fn review_requests_for_repositories(
        &self,
        _token_source: &TokenSource,
        _repositories: &[GitHubRepository],
    ) -> Result<PullRequestReviewRequests, WorkflowError> {
        Ok(PullRequestReviewRequests {
            viewer: AuthenticatedUser {
                login: String::new(),
            },
            requests: Vec::new(),
        })
    }

    /// Returns cached public display names for GitHub logins, refreshing stale entries best-effort.
    fn github_user_display_names(
        &self,
        _token_source: &TokenSource,
        _logins: &[String],
    ) -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    /// Loads repository-scoped PR facts and history, preserving each repository's failure.
    fn load_pull_requests(
        &self,
        environment: &RuntimeEnvironment,
        repositories: &BTreeMap<GitHubRepository, Vec<u64>>,
        source: PullRequestLoadSource<'_>,
        progress: &dyn ProgressSink,
    ) -> Result<Vec<LoadedRepositoryPullRequests>, WorkflowError>;

    /// Opens a URL in the platform default browser.
    fn open_url(&self, url: &str) -> io::Result<()>;

    /// Loads live status for either audience; GitHub personal status uses local cache maintenance.
    fn live_stack_status(
        &self,
        context: &LocalRepositoryContext,
        scope: StackStatusScope,
    ) -> Result<Option<StackStatusReport>, CommandError>;

    /// Discovers open PRs or MRs and omits repositories with no stack to display.
    fn global_stack_status_entries(
        &self,
        repositories: &[WorkRepository],
        request: &StackStatusRequest,
        environment: &RuntimeEnvironment,
        progress: &dyn ProgressSink,
    ) -> Vec<GlobalStackStatusEntry> {
        let mut entries = Vec::new();

        for (index, repository) in repositories.iter().enumerate() {
            let result =
                LocalRepositoryContext::discover(&environment.with_current_dir(&repository.root))
                    .map_err(CommandError::from)
                    .and_then(|context| self.live_stack_status(&context, request.scope));
            match result {
                Ok(None) => {}
                report => {
                    entries.extend(loaded_stack_entry(
                        repository,
                        display_path(&repository.root, environment),
                        report
                            .map(|report| report.expect("live report"))
                            .map_err(|error| error.to_string()),
                    ));
                    progress.percentage("Checking stack status", index + 1, repositories.len());
                    continue;
                }
            }
            let entry = stack_status_entry_for_repository(
                repository,
                environment,
                |context| {
                    let author = self
                        .authenticated_login(&context.token_source)
                        .map_err(|error| error.to_string())?;
                    self.authored_open_pull_requests(context, &author)
                        .map_err(|error| error.to_string())
                },
                |context, numbers| {
                    self.pull_request_statuses(context, numbers)
                        .map_err(CommandError::from)
                        .map_err(|error| error.to_string())
                },
                |context, branch| {
                    self.find_pull_request_for_head(context, branch)
                        .map_err(CommandError::from)
                        .map_err(|error| error.to_string())
                },
                |context| {
                    let workspace = self
                        .stack_trunk_status_workspace_facts(context)
                        .map_err(CommandError::from)
                        .map_err(|error| error.to_string())?;
                    self.stack_trunk_status_report(context, workspace)
                        .map(Some)
                        .map_err(CommandError::from)
                        .map_err(|error| error.to_string())
                },
            );
            if let Some(entry) = entry {
                entries.push(entry);
            }
            progress.percentage("Checking stack status", index + 1, repositories.len());
        }

        entries
    }

    /// Loads global remote-status rows, preserving layout order and filtering clean repos when requested.
    fn global_remote_status_entries(
        &self,
        repositories: &[WorkRepository],
        request: &RemoteStatusRequest,
        environment: &RuntimeEnvironment,
        progress: &dyn ProgressSink,
    ) -> Vec<GlobalStatusEntry> {
        let mut entries = Vec::new();

        for (index, repository) in repositories.iter().enumerate() {
            let local = environment.with_current_dir(&repository.root);
            let (repository_identity, result) = match RemoteStatusTarget::discover(&local) {
                Ok(target) => (
                    Some(target.repository()),
                    self.remote_status_report(&target)
                        .map_err(|error| error.to_string()),
                ),
                Err(error) => (None, Err(error.to_string())),
            };
            if !(request.changed
                && result
                    .as_ref()
                    .is_ok_and(|report| !status_report_has_changes(report)))
            {
                entries.push(GlobalStatusEntry {
                    key: Some(repository.key.clone()),
                    root: repository.root.clone(),
                    display_root: display_path(&repository.root, environment),
                    repository: repository_identity,
                    result,
                });
            }
            progress.percentage("Checking remote status", index + 1, repositories.len());
        }

        entries
    }

    /// Returns whether global fetch can safely mutate this repository without touching local work.
    fn global_fetch_ready(&self, workspace_root: &Path) -> Result<bool, JjError>;

    /// Fetches origin and applies jj stack repair/rebase behavior.
    fn fetch_origin_with_options(
        &self,
        target: &GitSyncTarget<'_>,
        options: FetchOptions,
    ) -> Result<FetchOutcome, JjError>;

    /// Moves the selected jj revisions or current change stack onto a stack target or trunk.
    fn move_stack(
        &self,
        workspace_root: &Path,
        revisions: &[String],
        target: &StackMoveTarget,
    ) -> Result<StackMoveOutcome, JjError>;

    /// Reads local branch ancestry from jj for stack metadata repair.
    fn local_stack_branches(
        &self,
        target: &GitSyncTarget<'_>,
    ) -> Result<Vec<LocalStackBranch>, JjError>;

    /// Reads local branch ancestry with jj-internal timing metrics for perf tracing.
    fn local_stack_branch_facts(
        &self,
        target: &GitSyncTarget<'_>,
    ) -> Result<LocalStackBranchFacts, JjError> {
        self.local_stack_branches(target)
            .map(LocalStackBranchFacts::from_branches)
    }

    /// Reads log-compatible local change aliases in one workspace load, omitting unusable targets.
    fn local_bookmark_change_aliases(
        &self,
        workspace_root: &Path,
        bookmarks: &[String],
    ) -> Result<BTreeMap<String, String>, JjError>;

    /// Resolves an exact local bookmark to its current commit, rejecting missing or conflicted targets.
    fn local_bookmark_commit_id(
        &self,
        workspace_root: &Path,
        branch: &str,
    ) -> Result<String, JjError>;

    /// Reads the local stack selected for PR publishing.
    fn stack_publish_facts(
        &self,
        target: &GitSyncTarget<'_>,
        selection: &StackPublishSelection,
    ) -> Result<StackPublishFacts, JjError>;

    /// Reads the local stack neighbourhood selected for read-only planning.
    fn stack_plan_facts(
        &self,
        target: &GitSyncTarget<'_>,
        selection: &StackPlanSelection,
    ) -> Result<StackPlanFacts, JjError>;

    /// Ensures the selected PR bookmark points at the selected jj commit.
    fn ensure_bookmark(
        &self,
        workspace_root: &Path,
        branch: &str,
        target_commit_id: &str,
    ) -> Result<BookmarkUpdate, JjError>;

    /// Ensures selected PR bookmarks point at their selected jj commits.
    fn ensure_bookmarks(
        &self,
        workspace_root: &Path,
        targets: &[(String, String)],
    ) -> Result<Vec<BookmarkUpdate>, JjError> {
        targets
            .iter()
            .map(|(branch, commit_id)| self.ensure_bookmark(workspace_root, branch, commit_id))
            .collect()
    }

    /// Pushes the selected bookmark through the jj Git transport boundary.
    fn push_bookmark(&self, workspace_root: &Path, branch: &str) -> Result<PushOutcome, JjError>;

    /// Pushes selected bookmarks and returns jj-internal timing metrics for perf tracing.
    fn push_bookmarks_with_metrics(
        &self,
        workspace_root: &Path,
        branches: &[String],
    ) -> Result<PushBookmarksOutcome, JjError> {
        branches
            .iter()
            .map(|branch| self.push_bookmark(workspace_root, branch))
            .collect::<Result<Vec<_>, _>>()
            .map(PushBookmarksOutcome::from_outcomes)
    }

    /// Optionally prepares sync by advancing the local trunk bookmark to current work.
    fn advance_trunk_for_sync(&self, workspace_root: &Path)
        -> Result<AdvanceTrunkOutcome, JjError>;

    /// Pushes all tracked fixed-origin bookmarks, including deleted bookmarks.
    fn push_tracked(&self, context: &RepositoryContext) -> Result<TrackedPushOutcome, JjError>;

    /// Returns changed files that tracked bookmark push would publish.
    fn changed_files_for_tracked_push(&self, workspace_root: &Path)
        -> Result<Vec<String>, JjError>;

    /// Returns changed files that selected bookmark pushes would publish.
    fn changed_files_for_bookmarks(
        &self,
        context: &RepositoryContext,
        branches: &[String],
    ) -> Result<Vec<String>, JjError>;

    /// Pushes one selected bookmarked revision when its update does not contain conflicted commits.
    fn push_syncable_revision(
        &self,
        context: &RepositoryContext,
        revision: Option<&str>,
    ) -> Result<SyncPushOutcome, JjError>;

    /// Pushes tracked bookmarks whose updates do not contain conflicted commits.
    fn push_syncable_tracked(&self, target: &GitSyncTarget<'_>)
        -> Result<SyncPushOutcome, JjError>;

    /// Pushes syncable tracked bookmarks and returns jj-internal timing metrics.
    fn push_syncable_tracked_with_metrics(
        &self,
        target: &GitSyncTarget<'_>,
    ) -> Result<SyncPushMetricsOutcome, JjError> {
        self.push_syncable_tracked(target)
            .map(SyncPushMetricsOutcome::from_outcome)
    }

    /// Returns the GitLab username used by the bookmark planner.
    fn gitlab_username(&self) -> Result<String, GitLabError>;

    /// Loads live lifecycle and ownership, and optionally checks that deletion won't strand open requests.
    fn stack_retirement_target(
        &self,
        _local: &LocalRepositoryContext,
        _key: &crate::repository::PrActionKey,
        _check_dependents: bool,
    ) -> Result<domain::RequestRetirement, CommandError> {
        Err(CommandError::Check {
            message: "Stack retirement is unavailable".to_owned(),
        })
    }

    /// Closes the exact hosted request and checks the result.
    fn close_stack_request(
        &self,
        _local: &LocalRepositoryContext,
        _key: &crate::repository::PrActionKey,
    ) -> Result<bool, CommandError> {
        Err(CommandError::Check {
            message: "Stack retirement is unavailable".to_owned(),
        })
    }

    /// Changes only readiness on an open GitHub request authored by the live viewer.
    fn set_github_pull_request_draft_state(
        &self,
        context: &RepositoryContext,
        number: u64,
        draft: bool,
    ) -> Result<bool, WorkflowError>;

    /// Changes only readiness on an open GitLab request authored by the live viewer.
    fn set_gitlab_merge_request_draft_state(
        &self,
        project: &str,
        iid: u64,
        draft: bool,
    ) -> Result<bool, GitLabError>;

    /// Resolves GitLab reviewer usernames against the project's effective members.
    fn gitlab_reviewer_accounts(
        &self,
        project: &str,
        usernames: &[String],
    ) -> Result<Vec<GitLabReviewer>, GitLabError>;

    /// Looks up an existing same-project merge request before publishing.
    fn gitlab_open_merge_request(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<Option<GitLabMergeRequest>, GitLabError>;

    /// Checks that an unscheduled target branch exists on GitLab.
    fn gitlab_branch_exists(&self, project: &str, branch: &str) -> Result<bool, GitLabError>;

    /// Creates or updates one GitLab merge request after the branches are pushed.
    fn publish_gitlab_merge_request(
        &self,
        project: &str,
        create: &GitLabMergeRequestCreate,
        existing: Option<GitLabMergeRequest>,
    ) -> Result<(GitLabPublishAction, GitLabMergeRequest), GitLabError>;

    /// Reconciles existing GitLab.com merge requests and retains partial results.
    fn sync_gitlab_merge_requests(
        &self,
        project: &str,
        bookmarks: &[&PushedBookmarkSummary],
    ) -> GitLabSyncReport;

    /// Syncs PR descriptions for tracked bookmark updates and returns PR metadata rendered by sync.
    fn sync_pull_requests(
        &self,
        context: &RepositoryContext,
        push: &TrackedPushOutcome,
        stack_metadata: &StackMetadata,
    ) -> Result<Vec<PullRequestRecord>, WorkflowError>;

    /// Builds PR metadata and bookmark intent before mutation.
    fn pull_request_plan(
        &self,
        context: &RepositoryContext,
        workspace: WorkspaceFacts,
        task_id: Option<String>,
        labels: Vec<String>,
        readiness: PullRequestReadiness,
    ) -> Result<PullRequestPlan, WorkflowError>;

    /// Creates or updates the GitHub PR after local bookmark state has been pushed.
    fn publish_pull_request(
        &self,
        context: &RepositoryContext,
        plan: PullRequestPlan,
        bookmark_update: BookmarkUpdate,
        push: PushOutcome,
        options: PullRequestPublishOptions,
    ) -> Result<PullRequestReport, WorkflowError>;

    /// Updates only PR metadata when the selected branch already matches GitHub.
    fn publish_pull_request_metadata_only(
        &self,
        context: &RepositoryContext,
        plan: PullRequestPlan,
        bookmark_update: BookmarkUpdate,
        push: PushOutcome,
    ) -> Result<PullRequestReport, WorkflowError>;
}

/// Production command boundary backed by jj and hosting API clients.
pub(super) struct ProductionServices<'environment> {
    environment: &'environment RuntimeEnvironment,
    pub(super) api_runtime: tokio::runtime::Runtime,
    gitlab_client: std::cell::OnceCell<GitLabClient>,
    github_cache: Arc<Mutex<GitHubFactCache>>,
    pull_request_fetch_budget: PullRequestFetchBudget,
}

impl<'environment> ProductionServices<'environment> {
    /// Builds production services with one runtime for hosting API requests.
    pub(super) fn new(environment: &'environment RuntimeEnvironment) -> io::Result<Self> {
        let api_runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;

        Ok(Self {
            environment,
            api_runtime,
            gitlab_client: std::cell::OnceCell::new(),
            github_cache: Arc::new(Mutex::new(GitHubFactCache::default())),
            pull_request_fetch_budget: PullRequestFetchBudget::default(),
        })
    }

    fn gitlab_client(&self) -> Result<&GitLabClient, GitLabError> {
        if let Some(api) = self.gitlab_client.get() {
            return Ok(api);
        }
        let api = GitLabClient::from_environment(self.environment)?;
        Ok(self.gitlab_client.get_or_init(|| api))
    }

    /// Fetches one prepared report, sharing the lazy GitLab client across the global scan.
    async fn fetch_remote_status_report(
        &self,
        target: &RemoteStatusTarget,
        facts: StatusWorkspaceFacts,
    ) -> Result<StatusReport, CommandError> {
        match target {
            RemoteStatusTarget::GitHub(context) => {
                let github = OctocrabGitHubClient::from_token_source(
                    &context.token_source,
                    self.environment,
                )
                .map_err(WorkflowError::from)?;
                Ok(domain::remote_status_report(context, facts, &github).await?)
            }
            RemoteStatusTarget::GitLab { remotes, .. } => {
                let error = |message: String| CommandError::Check { message };
                let api = self
                    .gitlab_client()
                    .map_err(|source| error(source.to_string()))?;
                domain::gitlab_remote_status_report(remotes, facts, api)
                    .await
                    .map_err(|source| error(source.to_string()))
            }
        }
    }

    fn traced_github_client(
        &self,
        context: &RepositoryContext,
    ) -> Result<TracedGitHubClient<OctocrabGitHubClient>, GitHubError> {
        self.traced_github_client_for_token_source_with_repo(
            &context.token_source,
            context.origin.github.slug(),
        )
    }

    fn traced_github_client_for_token_source(
        &self,
        token_source: &TokenSource,
    ) -> Result<TracedGitHubClient<OctocrabGitHubClient>, GitHubError> {
        self.traced_github_client_for_token_source_with_repo(token_source, "github".to_owned())
    }

    fn traced_github_client_for_token_source_with_repo(
        &self,
        token_source: &TokenSource,
        repo: String,
    ) -> Result<TracedGitHubClient<OctocrabGitHubClient>, GitHubError> {
        let perf = PerfLog::from_environment(self.environment);
        let mut span = perf.start("github.client", [perf_attr("repo", repo.clone())]);
        let result = OctocrabGitHubClient::from_token_source(token_source, self.environment);
        if let Err(error) = &result {
            span.record_error(error);
        }
        span.end();
        result.map(|inner| TracedGitHubClient {
            inner,
            perf,
            repo,
            cache: Arc::clone(&self.github_cache),
            durable_auth_cache: Some(DurableAuthCache {
                environment: self.environment.clone(),
                token_source: token_source.clone(),
            }),
        })
    }
}

fn record_fetch_trace_step(span: &mut PerfSpan, step: FetchTraceStep) {
    let diagnostic = step
        .attrs
        .iter()
        .any(|attr| attr.key == "diagnostic" && attr.value == FetchTraceValue::Bool(true));
    let attrs = step.attrs.into_iter().map(fetch_trace_attr_to_perf);
    if diagnostic {
        span.record_diagnostic(step.name, attrs, step.error.as_ref());
    } else {
        span.record_step_us(step.name, step.duration_us, attrs, step.error.as_ref());
    }
}

fn fetch_trace_attr_to_perf(attr: FetchTraceAttr) -> PerfAttr {
    perf_attr(attr.key, fetch_trace_value_to_perf(attr.value))
}

fn fetch_trace_value_to_perf(value: FetchTraceValue) -> PerfValue {
    match value {
        FetchTraceValue::String(value) => PerfValue::String(value),
        FetchTraceValue::U64(value) => PerfValue::U64(value),
        FetchTraceValue::I64(value) => PerfValue::I64(value),
        FetchTraceValue::Bool(value) => PerfValue::Bool(value),
    }
}

fn fetch_outcome_attrs(fetch: &FetchOutcome) -> Vec<PerfAttr> {
    vec![
        perf_attr("branch", &fetch.branch),
        perf_attr("changed_remote_bookmarks", fetch.changed_remote_bookmarks),
        perf_attr("changed_remote_tags", fetch.changed_remote_tags),
        perf_attr("abandoned_commits", fetch.abandoned_commits),
        perf_attr("rebased_trunk_children", fetch.rebased_trunk_children),
        perf_attr("rebased_descendants", fetch.rebased_descendants),
        perf_attr("skipped_trunk_children", fetch.skipped_trunk_children),
        perf_attr("current_repaired", fetch.current_repaired),
        perf_attr("rebased_commit_count", fetch.rebased_commits.len()),
    ]
}

#[derive(Debug, Default)]
struct GitHubFactCache {
    authenticated_user_by_token: BTreeMap<String, AuthenticatedUser>,
    repository_access_by_slug: BTreeMap<String, RepositoryAccess>,
    authored_open_pull_request_by_head:
        BTreeMap<(String, String, String), Option<PullRequestRecord>>,
    open_pull_request_by_head: BTreeMap<(String, String), Option<PullRequestRecord>>,
    pull_request_by_head: BTreeMap<(String, String), Option<PullRequestRecord>>,
    pull_request_by_number: BTreeMap<(String, u64), Option<PullRequestRecord>>,
}

struct TracedGitHubClient<C> {
    inner: C,
    perf: PerfLog,
    repo: String,
    cache: Arc<Mutex<GitHubFactCache>>,
    durable_auth_cache: Option<DurableAuthCache>,
}

struct DurableAuthCache {
    environment: RuntimeEnvironment,
    token_source: TokenSource,
}

impl<C> TracedGitHubClient<C> {
    fn start_span(
        &self,
        op: &'static str,
        repository: Option<&GitHubRepository>,
        attrs: impl IntoIterator<Item = PerfAttr>,
    ) -> PerfSpan {
        let mut attrs = attrs.into_iter().collect::<Vec<_>>();
        attrs.push(perf_attr(
            "repo",
            repository.map_or_else(|| self.repo.clone(), GitHubRepository::slug),
        ));
        self.perf.start(op, attrs)
    }

    fn finish<T>(
        &self,
        mut span: PerfSpan,
        result: Result<T, GitHubError>,
        attrs: impl IntoIterator<Item = PerfAttr>,
    ) -> Result<T, GitHubError> {
        span.set(attrs);
        if let Err(error) = &result {
            span.record_error(error);
        }
        span.end();
        result
    }

    fn auth_cache_key(&self) -> String {
        self.durable_auth_cache
            .as_ref()
            .map(|cache| cache.token_source.cache_key())
            .unwrap_or_else(|| "memory".to_owned())
    }

    fn durable_authenticated_user(&self, cache_key: &str) -> Option<AuthenticatedUser> {
        let cache_config = self.durable_auth_cache.as_ref()?;
        let cache = read_github_auth_cache(&cache_config.environment).ok()?;
        let login = cache.fresh_login(&cache_config.token_source, Utc::now())?;
        let user = AuthenticatedUser { login };
        self.cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned")
            .authenticated_user_by_token
            .insert(cache_key.to_owned(), user.clone());
        Some(user)
    }

    fn cache_authenticated_user(&self, cache_key: &str, user: &AuthenticatedUser) {
        self.cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned")
            .authenticated_user_by_token
            .insert(cache_key.to_owned(), user.clone());
        if let Some(cache_config) = &self.durable_auth_cache {
            if let Ok(mut cache) = read_github_auth_cache(&cache_config.environment) {
                cache.upsert_login(&cache_config.token_source, user.login.clone(), Utc::now());
                let _ = write_github_auth_cache(&cache_config.environment, &cache);
            }
        }
    }

    fn head_key(repository: &GitHubRepository, head: &PullRequestHead) -> (String, String) {
        (repository.slug(), head.label())
    }

    fn record_head_key(
        repository: &GitHubRepository,
        pull_request: &PullRequestRecord,
    ) -> (String, String) {
        let head = PullRequestHead::same_repository(&repository.owner, &pull_request.head_branch);
        Self::head_key(repository, &head)
    }

    fn number_key(repository: &GitHubRepository, number: u64) -> (String, u64) {
        (repository.slug(), number)
    }

    fn cache_open_pull_request_lookup(
        &self,
        repository: &GitHubRepository,
        head: &PullRequestHead,
        result: &Result<Option<PullRequestRecord>, GitHubError>,
    ) {
        let Ok(pull_request) = result else {
            return;
        };
        let mut cache = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned");
        cache
            .open_pull_request_by_head
            .insert(Self::head_key(repository, head), pull_request.clone());
        if let Some(pull_request) = pull_request {
            cache.pull_request_by_number.insert(
                Self::number_key(repository, pull_request.number),
                Some(pull_request.clone()),
            );
        }
    }

    fn cache_authored_open_pull_request_lookup(
        &self,
        repository: &GitHubRepository,
        head: &PullRequestHead,
        author: &str,
        result: &Result<Option<PullRequestRecord>, GitHubError>,
    ) {
        let Ok(pull_request) = result else {
            return;
        };
        let mut cache = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned");
        let (repo, head_label) = Self::head_key(repository, head);
        cache.authored_open_pull_request_by_head.insert(
            (repo.clone(), head_label.clone(), author.to_owned()),
            pull_request.clone(),
        );
        cache
            .open_pull_request_by_head
            .insert((repo, head_label), pull_request.clone());
        if let Some(pull_request) = pull_request {
            cache.pull_request_by_number.insert(
                Self::number_key(repository, pull_request.number),
                Some(pull_request.clone()),
            );
        }
    }

    fn cache_pull_request_for_head_lookup(
        &self,
        repository: &GitHubRepository,
        head: &PullRequestHead,
        result: &Result<Option<PullRequestRecord>, GitHubError>,
    ) {
        let Ok(pull_request) = result else {
            return;
        };
        let mut cache = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned");
        cache
            .pull_request_by_head
            .insert(Self::head_key(repository, head), pull_request.clone());
        if let Some(pull_request) = pull_request {
            cache.pull_request_by_number.insert(
                Self::number_key(repository, pull_request.number),
                Some(pull_request.clone()),
            );
        }
    }

    fn cache_pull_request_by_number_lookup(
        &self,
        repository: &GitHubRepository,
        number: u64,
        result: &Result<Option<PullRequestRecord>, GitHubError>,
    ) {
        let Ok(pull_request) = result else {
            return;
        };
        let mut cache = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned");
        cache
            .pull_request_by_number
            .insert(Self::number_key(repository, number), pull_request.clone());
        if let Some(pull_request) = pull_request {
            let head_key = Self::record_head_key(repository, pull_request);
            cache
                .pull_request_by_head
                .insert(head_key.clone(), Some(pull_request.clone()));
            if !pull_request.merged {
                cache
                    .open_pull_request_by_head
                    .insert(head_key, Some(pull_request.clone()));
            }
        }
    }

    fn cache_mutated_pull_request(
        &self,
        repository: &GitHubRepository,
        result: &Result<PullRequestRecord, GitHubError>,
    ) {
        let Ok(pull_request) = result else {
            return;
        };
        let mut cache = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned");
        cache.pull_request_by_number.insert(
            Self::number_key(repository, pull_request.number),
            Some(pull_request.clone()),
        );
        cache.open_pull_request_by_head.insert(
            Self::record_head_key(repository, pull_request),
            Some(pull_request.clone()),
        );
        cache.pull_request_by_head.insert(
            Self::record_head_key(repository, pull_request),
            Some(pull_request.clone()),
        );
    }

    async fn pull_request_statuses_chunk_traced(
        &self,
        span: &mut PerfSpan,
        repository: &GitHubRepository,
        chunk: &[u64],
        chunk_index: usize,
        chunk_count: usize,
        retry_count: &mut usize,
    ) -> Result<Vec<PullRequestStatusRecord>, GitHubError>
    where
        C: GitHubClient,
    {
        for attempt in 1..=PULL_REQUEST_STATUS_MAX_ATTEMPTS {
            let started = Instant::now();
            let result = github_request(
                "load pull request statuses",
                self.inner.pull_request_statuses(repository, chunk),
            )
            .await;
            let duration_us = duration_us(started.elapsed());
            let base_attrs = || {
                pull_request_status_chunk_attrs(
                    chunk,
                    chunk_index,
                    chunk_count,
                    attempt,
                    PULL_REQUEST_STATUS_MAX_ATTEMPTS,
                )
            };
            match result {
                Ok(statuses) => {
                    let mut attrs = base_attrs();
                    attrs.push(perf_attr("status_count", statuses.len()));
                    attrs.push(perf_attr("retry", attempt > 1));
                    span.record_step_us(
                        "pull_request_statuses.chunk",
                        duration_us,
                        attrs,
                        Option::<&GitHubError>::None,
                    );
                    return Ok(statuses);
                }
                Err(error) => {
                    let transient_error_kind = transient_github_error_kind(&error);
                    let will_retry = transient_error_kind.is_some()
                        && attempt < PULL_REQUEST_STATUS_MAX_ATTEMPTS;
                    let mut attrs = base_attrs();
                    attrs.push(perf_attr("transient_error", transient_error_kind.is_some()));
                    if let Some(kind) = transient_error_kind {
                        attrs.push(perf_attr("transient_error_kind", kind));
                    }
                    attrs.push(perf_attr("will_retry", will_retry));
                    span.record_step_us(
                        "pull_request_statuses.chunk",
                        duration_us,
                        attrs,
                        Some(&error),
                    );
                    if will_retry {
                        *retry_count += 1;
                        tokio::time::sleep(Duration::from_millis(
                            PULL_REQUEST_STATUS_RETRY_DELAY_MS,
                        ))
                        .await;
                        continue;
                    }
                    return Err(error);
                }
            }
        }

        unreachable!("pull request status retry loop always returns")
    }
}

fn cached_pull_request_lookup_result(
    value: Option<PullRequestRecord>,
) -> Result<Option<PullRequestRecord>, GitHubError> {
    Ok(value)
}

fn cached_pull_request_lookup_attrs(
    result: &Result<Option<PullRequestRecord>, GitHubError>,
) -> Vec<PerfAttr> {
    let mut attrs = pull_request_lookup_attrs(result);
    attrs.push(perf_attr("cache_hit", true));
    attrs
}

fn uncached_pull_request_lookup_attrs(
    result: &Result<Option<PullRequestRecord>, GitHubError>,
) -> Vec<PerfAttr> {
    let mut attrs = pull_request_lookup_attrs(result);
    attrs.push(perf_attr("cache_hit", false));
    attrs
}

fn unique_pull_request_numbers(numbers: &[u64]) -> Vec<u64> {
    let mut seen = BTreeSet::new();
    numbers
        .iter()
        .copied()
        .filter(|number| seen.insert(*number))
        .collect()
}

const GITHUB_API_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const PULL_REQUEST_STATUS_MAX_ATTEMPTS: usize = 2;
const PULL_REQUEST_STATUS_RETRY_DELAY_MS: u64 = 250;

async fn github_request<T, F>(operation: &'static str, future: F) -> Result<T, GitHubError>
where
    T: Send,
    F: Future<Output = Result<T, GitHubError>> + Send,
{
    github_request_with_timeout(operation, GITHUB_API_REQUEST_TIMEOUT, future).await
}

async fn github_request_with_timeout<T, F>(
    operation: &'static str,
    timeout: Duration,
    future: F,
) -> Result<T, GitHubError>
where
    T: Send,
    F: Future<Output = Result<T, GitHubError>> + Send,
{
    match tokio::time::timeout(timeout, future).await {
        Ok(result) => result,
        Err(_) => Err(GitHubError::Timeout {
            operation,
            timeout_ms: timeout.as_millis(),
        }),
    }
}

fn review_request_inbox_attrs(inbox: &PullRequestReviewRequests) -> Vec<PerfAttr> {
    let repository_count = inbox
        .requests
        .iter()
        .map(|request| &request.repository)
        .collect::<BTreeSet<_>>()
        .len();
    vec![
        perf_attr("request_count", inbox.requests.len()),
        perf_attr("repository_count", repository_count),
        perf_attr("viewer", &inbox.viewer.login),
    ]
}

fn pull_request_status_chunk_attrs(
    numbers: &[u64],
    chunk_index: usize,
    chunk_count: usize,
    attempt: usize,
    max_attempts: usize,
) -> Vec<PerfAttr> {
    let mut attrs = vec![
        perf_attr("chunk_index", chunk_index),
        perf_attr("chunk_count", chunk_count),
        perf_attr("attempt", attempt),
        perf_attr("max_attempts", max_attempts),
        perf_attr("number_count", numbers.len()),
    ];
    if let Some(first) = numbers.first() {
        attrs.push(perf_attr("first_number", *first));
    }
    if let Some(last) = numbers.last() {
        attrs.push(perf_attr("last_number", *last));
    }
    attrs
}

fn transient_github_error_kind(error: &GitHubError) -> Option<&'static str> {
    match error {
        GitHubError::Timeout { .. } => Some("timeout"),
        GitHubError::RateLimitExceeded { .. } => Some("rate_limit"),
        GitHubError::Api { source, .. } => transient_octocrab_error_kind(source),
        GitHubError::ApiResponse { status, .. } if *status == 429 => Some("rate_limit"),
        GitHubError::ApiResponse { status, .. } if (500..=599).contains(status) => Some("server"),
        _ => None,
    }
}

fn transient_octocrab_error_kind(error: &octocrab::Error) -> Option<&'static str> {
    match error {
        octocrab::Error::Hyper { .. } => Some("hyper"),
        octocrab::Error::Http { .. } => Some("http"),
        octocrab::Error::Service { .. } => Some("service"),
        octocrab::Error::Graphql { .. } => Some("graphql"),
        octocrab::Error::GitHub { source, .. } if source.status_code.as_u16() == 429 => {
            Some("rate_limit")
        }
        octocrab::Error::GitHub { source, .. } if source.status_code.is_server_error() => {
            Some("server")
        }
        _ => None,
    }
}

fn unique_display_name_logins(logins: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    logins
        .iter()
        .map(|login| login.trim())
        .filter(|login| !login.is_empty())
        .filter(|login| seen.insert((*login).to_owned()))
        .map(str::to_owned)
        .collect()
}

#[async_trait::async_trait]
impl<C> GitHubClient for TracedGitHubClient<C>
where
    C: GitHubClient,
{
    async fn authenticated_user(&self) -> Result<AuthenticatedUser, GitHubError> {
        let span = self.start_span("github.authenticated_user", None, Vec::new());
        let cache_key = self.auth_cache_key();
        if let Some(user) = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned")
            .authenticated_user_by_token
            .get(&cache_key)
            .cloned()
        {
            return self.finish(
                span,
                Ok(user),
                [
                    perf_attr("cache_hit", true),
                    perf_attr("cache_scope", "memory"),
                ],
            );
        }
        if let Some(user) = self.durable_authenticated_user(&cache_key) {
            return self.finish(
                span,
                Ok(user),
                [
                    perf_attr("cache_hit", true),
                    perf_attr("cache_scope", "durable"),
                ],
            );
        }

        let result =
            github_request("load authenticated user", self.inner.authenticated_user()).await;
        if let Ok(user) = &result {
            self.cache_authenticated_user(&cache_key, user);
        }
        self.finish(
            span,
            result,
            [
                perf_attr("cache_hit", false),
                perf_attr("cache_scope", "none"),
            ],
        )
    }

    async fn repository_access(
        &self,
        repository: &GitHubRepository,
    ) -> Result<RepositoryAccess, GitHubError> {
        let span = self.start_span("github.repository_access", Some(repository), Vec::new());
        let slug = repository.slug();
        if let Some(access) = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned")
            .repository_access_by_slug
            .get(&slug)
            .cloned()
        {
            return self.finish(span, Ok(access), [perf_attr("cache_hit", true)]);
        }

        let result = github_request(
            "check repository access",
            self.inner.repository_access(repository),
        )
        .await;
        if let Ok(access) = &result {
            self.cache
                .lock()
                .expect("GitHub fact cache lock is not poisoned")
                .repository_access_by_slug
                .insert(slug, access.clone());
        }
        self.finish(span, result, [perf_attr("cache_hit", false)])
    }

    async fn repository_fork(
        &self,
        repository: &GitHubRepository,
    ) -> Result<Option<RepositoryFork>, GitHubError> {
        let span = self.start_span("github.repository_fork", Some(repository), Vec::new());
        let result = github_request(
            "load repository fork source",
            self.inner.repository_fork(repository),
        )
        .await;
        let attrs = result
            .as_ref()
            .map(|fork| vec![perf_attr("found", fork.is_some())])
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn create_repository(
        &self,
        repository: &GitHubRepository,
        private: bool,
    ) -> Result<RepositoryCreation, GitHubError> {
        let span = self.start_span(
            "github.create_repository",
            Some(repository),
            [perf_attr("private", private)],
        );
        let result = github_request(
            "create repository",
            self.inner.create_repository(repository, private),
        )
        .await;
        self.finish(span, result, Vec::new())
    }

    async fn branch_head_sha(
        &self,
        repository: &GitHubRepository,
        branch: &str,
    ) -> Result<String, GitHubError> {
        let span = self.start_span(
            "github.branch_head_sha",
            Some(repository),
            [perf_attr("branch", branch)],
        );
        let result = github_request(
            "get branch head",
            self.inner.branch_head_sha(repository, branch),
        )
        .await;
        let attrs = result
            .as_ref()
            .map(|sha| vec![perf_attr("head_sha", sha)])
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn compare_commits(
        &self,
        repository: &GitHubRepository,
        base: &str,
        head: &str,
    ) -> Result<CommitComparison, GitHubError> {
        let span = self.start_span(
            "github.compare_commits",
            Some(repository),
            [perf_attr("base", base), perf_attr("head", head)],
        );
        let result = github_request(
            "compare commits",
            self.inner.compare_commits(repository, base, head),
        )
        .await;
        let attrs = result
            .as_ref()
            .map(compare_commits_result_attrs)
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn find_authored_open_pull_request_for_head(
        &self,
        repository: &GitHubRepository,
        head: &PullRequestHead,
        author: &str,
    ) -> Result<Option<PullRequestRecord>, GitHubError> {
        let span = self.start_span(
            "github.find_authored_open_pull_request_for_head",
            Some(repository),
            [
                perf_attr("head", head.label()),
                perf_attr("head_branch", &head.branch),
                perf_attr("author", author),
            ],
        );
        let key = {
            let (repo, head_label) = Self::head_key(repository, head);
            (repo, head_label, author.to_owned())
        };
        if let Some(cached) = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned")
            .authored_open_pull_request_by_head
            .get(&key)
            .cloned()
        {
            let result = cached_pull_request_lookup_result(cached);
            let attrs = cached_pull_request_lookup_attrs(&result);
            return self.finish(span, result, attrs);
        }

        let result = github_request(
            "find authored open pull request",
            self.inner
                .find_authored_open_pull_request_for_head(repository, head, author),
        )
        .await;
        self.cache_authored_open_pull_request_lookup(repository, head, author, &result);
        let attrs = uncached_pull_request_lookup_attrs(&result);
        self.finish(span, result, attrs)
    }

    async fn authored_open_pull_requests(
        &self,
        repository: &GitHubRepository,
        author: &str,
    ) -> Result<Vec<PullRequestRecord>, GitHubError> {
        let span = self.start_span(
            "github.authored_open_pull_requests",
            Some(repository),
            [perf_attr("author", author)],
        );
        let result = github_request(
            "search authored open pull requests",
            self.inner.authored_open_pull_requests(repository, author),
        )
        .await;
        let attrs = result
            .as_ref()
            .map(|pull_requests| vec![perf_attr("pull_request_count", pull_requests.len())])
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn authored_pull_request_inventory(
        &self,
    ) -> Result<AuthoredPullRequestInventory, GitHubError> {
        let span = self.start_span("github.authored_pull_request_inventory", None, Vec::new());
        let result = github_request(
            "load authored pull request inventory",
            self.inner.authored_pull_request_inventory(),
        )
        .await;
        let attrs = if let Ok(inventory) = &result {
            self.cache_authenticated_user(&self.auth_cache_key(), &inventory.viewer);
            vec![
                perf_attr("repository_count", inventory.repositories.len()),
                perf_attr(
                    "pull_request_count",
                    inventory.repositories.values().map(Vec::len).sum::<usize>(),
                ),
            ]
        } else {
            Vec::new()
        };
        self.finish(span, result, attrs)
    }

    async fn find_open_pull_request(
        &self,
        repository: &GitHubRepository,
        head: &PullRequestHead,
    ) -> Result<Option<PullRequestRecord>, GitHubError> {
        let span = self.start_span(
            "github.find_open_pull_request",
            Some(repository),
            [
                perf_attr("head", head.label()),
                perf_attr("head_branch", &head.branch),
            ],
        );
        let key = Self::head_key(repository, head);
        if let Some(cached) = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned")
            .open_pull_request_by_head
            .get(&key)
            .cloned()
        {
            let result = cached_pull_request_lookup_result(cached);
            let attrs = cached_pull_request_lookup_attrs(&result);
            return self.finish(span, result, attrs);
        }

        let result = github_request(
            "find open pull request",
            self.inner.find_open_pull_request(repository, head),
        )
        .await;
        self.cache_open_pull_request_lookup(repository, head, &result);
        let attrs = uncached_pull_request_lookup_attrs(&result);
        self.finish(span, result, attrs)
    }

    async fn find_pull_request_for_head(
        &self,
        repository: &GitHubRepository,
        head: &PullRequestHead,
    ) -> Result<Option<PullRequestRecord>, GitHubError> {
        let span = self.start_span(
            "github.find_pull_request_for_head",
            Some(repository),
            [
                perf_attr("head", head.label()),
                perf_attr("head_branch", &head.branch),
            ],
        );
        let key = Self::head_key(repository, head);
        if let Some(cached) = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned")
            .pull_request_by_head
            .get(&key)
            .cloned()
        {
            let result = cached_pull_request_lookup_result(cached);
            let attrs = cached_pull_request_lookup_attrs(&result);
            return self.finish(span, result, attrs);
        }

        let result = github_request(
            "find pull request",
            self.inner.find_pull_request_for_head(repository, head),
        )
        .await;
        self.cache_pull_request_for_head_lookup(repository, head, &result);
        let attrs = uncached_pull_request_lookup_attrs(&result);
        self.finish(span, result, attrs)
    }

    async fn find_pull_request_by_number(
        &self,
        repository: &GitHubRepository,
        number: u64,
    ) -> Result<Option<PullRequestRecord>, GitHubError> {
        let span = self.start_span(
            "github.find_pull_request_by_number",
            Some(repository),
            [perf_attr("number", number)],
        );
        let key = Self::number_key(repository, number);
        if let Some(cached) = self
            .cache
            .lock()
            .expect("GitHub fact cache lock is not poisoned")
            .pull_request_by_number
            .get(&key)
            .cloned()
        {
            let result = cached_pull_request_lookup_result(cached);
            let attrs = cached_pull_request_lookup_attrs(&result);
            return self.finish(span, result, attrs);
        }

        let result = github_request(
            "find pull request by number",
            self.inner.find_pull_request_by_number(repository, number),
        )
        .await;
        self.cache_pull_request_by_number_lookup(repository, number, &result);
        let attrs = uncached_pull_request_lookup_attrs(&result);
        self.finish(span, result, attrs)
    }

    async fn find_pull_requests_by_numbers(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<PullRequestRecord>, GitHubError> {
        let requested_numbers = unique_pull_request_numbers(numbers);
        let mut span = self.start_span(
            "github.find_pull_requests_by_numbers",
            Some(repository),
            [perf_attr("number_count", requested_numbers.len())],
        );
        let (mut pull_requests_by_number, missing_numbers) = {
            let cache = self
                .cache
                .lock()
                .expect("GitHub fact cache lock is not poisoned");
            let mut pull_requests_by_number = BTreeMap::new();
            let mut missing_numbers = Vec::new();
            for number in &requested_numbers {
                match cache
                    .pull_request_by_number
                    .get(&Self::number_key(repository, *number))
                    .cloned()
                {
                    Some(Some(pull_request)) => {
                        pull_requests_by_number.insert(*number, pull_request);
                    }
                    Some(None) => {}
                    None => missing_numbers.push(*number),
                }
            }
            (pull_requests_by_number, missing_numbers)
        };

        if !missing_numbers.is_empty() {
            let loaded_pull_requests = match github_request(
                "load pull requests by number",
                self.inner
                    .find_pull_requests_by_numbers(repository, &missing_numbers),
            )
            .await
            {
                Ok(pull_requests) => pull_requests,
                Err(error) => return self.finish(span, Err(error), Vec::new()),
            };
            for number in &missing_numbers {
                let pull_request = loaded_pull_requests
                    .iter()
                    .find(|pull_request| pull_request.number == *number)
                    .cloned();
                self.cache_pull_request_by_number_lookup(repository, *number, &Ok(pull_request));
            }
            for pull_request in loaded_pull_requests {
                pull_requests_by_number.insert(pull_request.number, pull_request);
            }
        }

        let pull_requests = requested_numbers
            .iter()
            .filter_map(|number| pull_requests_by_number.get(number).cloned())
            .collect::<Vec<_>>();
        for pull_request in &pull_requests {
            let mut attrs = pull_request_fact_attrs(pull_request);
            attrs.push(perf_attr(
                "cache_hit",
                !missing_numbers.contains(&pull_request.number),
            ));
            span.record_diagnostic("pull_request_fact", attrs, None::<&GitHubError>);
        }
        self.finish(
            span,
            Ok(pull_requests),
            [
                perf_attr(
                    "cache_hit_count",
                    requested_numbers.len() - missing_numbers.len(),
                ),
                perf_attr("miss_count", missing_numbers.len()),
                perf_attr("found_count", pull_requests_by_number.len()),
            ],
        )
    }

    async fn pull_request_update_summaries(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<PullRequestUpdateSummary>, GitHubError> {
        let requested_numbers = unique_pull_request_numbers(numbers);
        let span = self.start_span(
            "github.pull_request_update_summaries",
            Some(repository),
            [
                perf_attr("number_count", numbers.len()),
                perf_attr("unique_number_count", requested_numbers.len()),
            ],
        );
        let result = github_request(
            "load pull request update summaries",
            self.inner
                .pull_request_update_summaries(repository, &requested_numbers),
        )
        .await;
        let attrs = result
            .as_ref()
            .map(|summaries| vec![perf_attr("summary_count", summaries.len())])
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn pull_request_statuses(
        &self,
        repository: &GitHubRepository,
        numbers: &[u64],
    ) -> Result<Vec<PullRequestStatusRecord>, GitHubError> {
        let requested_numbers = unique_pull_request_numbers(numbers);
        let chunk_count = pull_request_status_chunk_count(requested_numbers.len());
        let mut span = self.start_span(
            "github.pull_request_statuses",
            Some(repository),
            [
                perf_attr("number_count", numbers.len()),
                perf_attr("unique_number_count", requested_numbers.len()),
                perf_attr("chunk_count", chunk_count),
                perf_attr("chunk_size", PULL_REQUEST_STATUS_BATCH_SIZE),
            ],
        );
        let mut statuses = Vec::new();
        let mut retry_count = 0_usize;
        for (chunk_index, chunk) in requested_numbers
            .chunks(PULL_REQUEST_STATUS_BATCH_SIZE)
            .enumerate()
        {
            let chunk_statuses = self
                .pull_request_statuses_chunk_traced(
                    &mut span,
                    repository,
                    chunk,
                    chunk_index,
                    chunk_count,
                    &mut retry_count,
                )
                .await;
            match chunk_statuses {
                Ok(chunk_statuses) => statuses.extend(chunk_statuses),
                Err(error) => {
                    return self.finish(
                        span,
                        Err(error),
                        [
                            perf_attr("retry_count", retry_count),
                            perf_attr("status_count", statuses.len()),
                            perf_attr("completed_chunk_count", chunk_index),
                        ],
                    );
                }
            }
        }

        self.finish(
            span,
            Ok(statuses.clone()),
            [
                perf_attr("retry_count", retry_count),
                perf_attr("status_count", statuses.len()),
                perf_attr("completed_chunk_count", chunk_count),
            ],
        )
    }

    async fn review_requests(&self) -> Result<PullRequestReviewRequests, GitHubError> {
        let span = self.start_span("github.review_requests", None, Vec::new());
        let result = github_request("search review requests", self.inner.review_requests()).await;
        let attrs = result
            .as_ref()
            .map(review_request_inbox_attrs)
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn review_requests_for_repositories(
        &self,
        repositories: &[GitHubRepository],
    ) -> Result<PullRequestReviewRequests, GitHubError> {
        let span = self.start_span(
            "github.review_requests_for_repositories",
            None,
            [perf_attr("requested_repository_count", repositories.len())],
        );
        let result = github_request(
            "search review requests",
            self.inner.review_requests_for_repositories(repositories),
        )
        .await;
        let attrs = result
            .as_ref()
            .map(review_request_inbox_attrs)
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn user_profiles(
        &self,
        logins: &[String],
    ) -> Result<Vec<GitHubUserProfile>, GitHubError> {
        let span = self.start_span(
            "github.user_profiles",
            None,
            [perf_attr("login_count", logins.len())],
        );
        let result = github_request("load user profiles", self.inner.user_profiles(logins)).await;
        let attrs = result
            .as_ref()
            .map(|profiles| vec![perf_attr("profile_count", profiles.len())])
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn pull_request_suggested_reviewers(
        &self,
        repository: &GitHubRepository,
        number: u64,
    ) -> Result<Vec<String>, GitHubError> {
        let span = self.start_span(
            "github.pull_request_suggested_reviewers",
            Some(repository),
            [perf_attr("number", number)],
        );
        let result = github_request(
            "load suggested reviewers",
            self.inner
                .pull_request_suggested_reviewers(repository, number),
        )
        .await;
        let attrs = result
            .as_ref()
            .map(|reviewers| vec![perf_attr("reviewer_count", reviewers.len())])
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn create_pull_request(
        &self,
        repository: &GitHubRepository,
        request: PullRequestCreate,
    ) -> Result<PullRequestRecord, GitHubError> {
        let span = self.start_span(
            "github.create_pull_request",
            Some(repository),
            [
                perf_attr("head", request.head.label()),
                perf_attr("head_branch", &request.head.branch),
                perf_attr("base", &request.base),
                perf_attr("draft", request.draft),
            ],
        );
        let result = github_request(
            "create pull request",
            self.inner.create_pull_request(repository, request),
        )
        .await;
        self.cache_mutated_pull_request(repository, &result);
        let attrs = pull_request_record_attrs(&result);
        self.finish(span, result, attrs)
    }

    async fn update_pull_request(
        &self,
        repository: &GitHubRepository,
        number: u64,
        request: PullRequestUpdate,
    ) -> Result<PullRequestRecord, GitHubError> {
        let previous = self.cache.lock().ok().and_then(|cache| {
            cache
                .pull_request_by_number
                .get(&Self::number_key(repository, number))
                .cloned()
                .flatten()
        });
        let span = self.start_span(
            "github.update_pull_request",
            Some(repository),
            pull_request_update_attrs(number, &request, previous.as_ref()),
        );
        let result = github_request(
            "update pull request",
            self.inner.update_pull_request(repository, number, request),
        )
        .await;
        self.cache_mutated_pull_request(repository, &result);
        let attrs = pull_request_record_attrs(&result);
        self.finish(span, result, attrs)
    }

    async fn mark_pull_request_ready(
        &self,
        repository: &GitHubRepository,
        number: u64,
    ) -> Result<PullRequestRecord, GitHubError> {
        let span = self.start_span(
            "github.mark_pull_request_ready",
            Some(repository),
            [perf_attr("number", number)],
        );
        let result = github_request(
            "mark pull request ready",
            self.inner.mark_pull_request_ready(repository, number),
        )
        .await;
        self.cache_mutated_pull_request(repository, &result);
        let attrs = pull_request_record_attrs(&result);
        self.finish(span, result, attrs)
    }

    async fn convert_pull_request_to_draft(
        &self,
        repository: &GitHubRepository,
        number: u64,
    ) -> Result<PullRequestRecord, GitHubError> {
        let span = self.start_span(
            "github.convert_pull_request_to_draft",
            Some(repository),
            [perf_attr("number", number)],
        );
        let result = github_request(
            "convert pull request to draft",
            self.inner.convert_pull_request_to_draft(repository, number),
        )
        .await;
        self.cache_mutated_pull_request(repository, &result);
        let attrs = pull_request_record_attrs(&result);
        self.finish(span, result, attrs)
    }

    async fn pull_request_labels(
        &self,
        repository: &GitHubRepository,
        number: u64,
    ) -> Result<Vec<String>, GitHubError> {
        let span = self.start_span(
            "github.pull_request_labels",
            Some(repository),
            [perf_attr("number", number)],
        );
        let result = github_request(
            "load pull request labels",
            self.inner.pull_request_labels(repository, number),
        )
        .await;
        let attrs = result
            .as_ref()
            .map(|labels| vec![perf_attr("label_count", labels.len())])
            .unwrap_or_default();
        self.finish(span, result, attrs)
    }

    async fn add_labels(
        &self,
        repository: &GitHubRepository,
        number: u64,
        labels: Vec<String>,
    ) -> Result<LabelApplyResult, GitHubError> {
        let span = self.start_span(
            "github.add_labels",
            Some(repository),
            [
                perf_attr("number", number),
                perf_attr("label_count", labels.len()),
            ],
        );
        let result = github_request(
            "add pull request labels",
            self.inner.add_labels(repository, number, labels),
        )
        .await;
        self.finish(span, result, Vec::new())
    }

    async fn sync_reviewers(
        &self,
        repository: &GitHubRepository,
        number: u64,
        desired: ReviewerSelection,
    ) -> Result<ReviewerSyncResult, GitHubError> {
        let span = self.start_span(
            "github.sync_reviewers",
            Some(repository),
            [
                perf_attr("number", number),
                perf_attr("user_count", desired.users.len()),
                perf_attr("team_count", desired.teams.len()),
            ],
        );
        let result = github_request(
            "sync pull request reviewers",
            self.inner.sync_reviewers(repository, number, desired),
        )
        .await;
        self.finish(span, result, Vec::new())
    }
}

fn pull_request_status_chunk_count(number_count: usize) -> usize {
    if number_count == 0 {
        0
    } else {
        number_count.div_ceil(PULL_REQUEST_STATUS_BATCH_SIZE)
    }
}

fn compare_commits_result_attrs(comparison: &CommitComparison) -> Vec<PerfAttr> {
    vec![
        perf_attr(
            "comparison_status",
            comparison_status_label(comparison.status),
        ),
        perf_attr("ahead_by", comparison.ahead_by),
        perf_attr("behind_by", comparison.behind_by),
        perf_attr(
            "identical",
            comparison.status == ComparisonStatus::Identical,
        ),
    ]
}

fn comparison_status_label(status: ComparisonStatus) -> &'static str {
    match status {
        ComparisonStatus::Ahead => "ahead",
        ComparisonStatus::Behind => "behind",
        ComparisonStatus::Diverged => "diverged",
        ComparisonStatus::Identical => "identical",
        ComparisonStatus::Unknown => "unknown",
    }
}

fn pull_request_lookup_attrs(
    result: &Result<Option<PullRequestRecord>, GitHubError>,
) -> Vec<PerfAttr> {
    match result {
        Ok(Some(pull_request)) => {
            let mut attrs = pull_request_fact_attrs(pull_request);
            attrs.push(perf_attr("found", true));
            attrs
        }
        Ok(None) => vec![perf_attr("found", false)],
        Err(_) => Vec::new(),
    }
}

fn pull_request_record_attrs(result: &Result<PullRequestRecord, GitHubError>) -> Vec<PerfAttr> {
    match result {
        Ok(pull_request) => pull_request_fact_attrs(pull_request),
        Err(_) => Vec::new(),
    }
}

struct CapturedCommandOutput {
    status: std::process::ExitStatus,
    output: String,
}

fn run_captured_command(cwd: &Path, command: &[String]) -> io::Result<CapturedCommandOutput> {
    check_interrupted()?;
    let mut command = command.iter();
    let program = command
        .next()
        .expect("configured commands are validated as non-empty");
    let mut output_file = tempfile::tempfile()?;
    let status = ProcessCommand::new(program)
        .args(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(output_file.try_clone()?))
        .stderr(Stdio::from(output_file.try_clone()?))
        .status()?;

    output_file.seek(SeekFrom::Start(0))?;
    let mut output = Vec::new();
    output_file.read_to_end(&mut output)?;
    let output = String::from_utf8_lossy(&output).into_owned();

    Ok(CapturedCommandOutput { status, output })
}

fn stack_retirement_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::Check {
        message: error.to_string(),
    }
}

fn stack_base_policy(strategy: RepoSyncRebaseStrategy) -> StackBasePolicy {
    if strategy == RepoSyncRebaseStrategy::StackGreenPullRequests {
        StackBasePolicy::AllowHistoricalTrunkBase
    } else {
        StackBasePolicy::CurrentTrunk
    }
}

/// Loads jj-lib state after jj has captured pending working-copy changes.
fn load_current_jj_workspace(context: &RepositoryContext) -> Result<JjWorkspace, JjError> {
    load_jj_workspace_after_snapshot(&context.workspace_root)
}

fn load_jj_workspace_after_snapshot(workspace_root: &Path) -> Result<JjWorkspace, JjError> {
    check_jj_interrupted()?;
    JjWorkspace::load_after_working_copy_snapshot(workspace_root)
}

/// Checks cancellation before starting a new jj operation, never during its transaction.
fn load_jj_workspace(root: impl Into<PathBuf>) -> Result<JjWorkspace, JjError> {
    check_jj_interrupted()?;
    JjWorkspace::load(root)
}

/// Loads remote status facts from a freshly snapshotted working-copy view.
fn load_status_workspace_facts(
    context: &RepositoryContext,
) -> Result<StatusWorkspaceFacts, JjError> {
    load_current_jj_workspace(context)?.status_facts(
        context
            .github_remotes
            .iter()
            .map(|remote| remote.name.as_str()),
    )
}

/// Reuses the cached trunk and unpublished-work calculation for both hosts.
fn load_remote_status_workspace_facts(
    target: &RemoteStatusTarget,
) -> Result<StatusWorkspaceFacts, JjError> {
    match target {
        RemoteStatusTarget::GitHub(context) => load_status_workspace_facts(context),
        RemoteStatusTarget::GitLab {
            workspace_root,
            remotes,
            ..
        } => load_jj_workspace_after_snapshot(workspace_root)?
            .status_facts(remotes.iter().map(|remote| remote.name.as_str())),
    }
}

fn load_stack_trunk_status_workspace_facts(
    context: &RepositoryContext,
) -> Result<StatusWorkspaceFacts, JjError> {
    load_current_jj_workspace(context)?.stack_trunk_status_facts(
        context
            .github_remotes
            .iter()
            .map(|remote| remote.name.as_str()),
    )
}

impl CommandServices for ProductionServices<'_> {
    fn request_feedback(
        &self,
        local: &LocalRepositoryContext,
        origin: &ResolvedOrigin<'_>,
        sha: &str,
    ) -> Result<domain::RequestFeedback, CommandError> {
        use super::feedback::feedback_error;

        self.api_runtime.block_on(async {
            match origin.repository.provider {
                LayoutProvider::GitHub if origin.repository.host == "github.com" => {
                    let repo = GitHubRepository::parse(origin.remote_url)
                        .map_err(|_| feedback_error("Feedback requires a valid GitHub origin"))?;
                    let client = self
                        .traced_github_client_for_token_source_with_repo(
                            &local.token_source,
                            repo.slug(),
                        )
                        .map_err(|error| feedback_error(error.to_string()))?;
                    client
                        .inner
                        .request_feedback(&repo, sha)
                        .await
                        .map_err(feedback_error)
                }
                LayoutProvider::GitLab if origin.repository.supports_gitlab_api() => {
                    let client = self
                        .gitlab_client()
                        .map_err(|error| feedback_error(error.to_string()))?;
                    client
                        .request_feedback(&origin.repository.slug(), sha)
                        .await
                        .map_err(feedback_error)
                }
                _ => Err(feedback_error(format!(
                    "Feedback API is not supported on {}",
                    origin.repository.host
                ))),
            }
        })
    }

    fn workspace_log(
        &self,
        annotations: &[LogBookmarkAnnotation],
        timings: &mut LogTimings,
    ) -> Result<String, JjError> {
        JjWorkspace::current_workspace_log_with_timings(
            self.environment.current_dir(),
            annotations,
            timings,
        )
    }

    fn current_diff(&self, current_dir: &Path, options: &DiffOptions) -> Result<String, JjError> {
        run_current_diff(current_dir, options)?;
        Ok(String::new())
    }

    fn previous_commit_log(&self, current_dir: &Path) -> Result<String, JjError> {
        check_jj_interrupted()?;
        JjWorkspace::move_to_previous_commit_and_render_log(current_dir)
    }

    fn next_commit_log(&self, current_dir: &Path) -> Result<String, JjError> {
        check_jj_interrupted()?;
        JjWorkspace::move_to_next_commit_and_render_log(current_dir)
    }

    fn clone_repository(&self, current_dir: &Path, plan: &ClonePlan) -> Result<(), JjError> {
        check_jj_interrupted()?;
        run_jj_git_clone(current_dir, &plan.remote_url, &plan.destination)
    }

    fn init_repository(&self, current_dir: &Path) -> Result<(), JjError> {
        check_jj_interrupted()?;
        run_jj_git_init(current_dir)
    }

    fn add_workspace(
        &self,
        current_dir: &Path,
        options: &WorkspaceAddOptions,
    ) -> Result<(), JjError> {
        check_jj_interrupted()?;
        run_jj_workspace_add(current_dir, options)
    }

    fn workspace_entries(&self, current_dir: &Path) -> Result<Vec<WorkspaceEntry>, JjError> {
        jj_workspace_entries(current_dir)
    }

    fn current_workspace_entry(&self, current_dir: &Path) -> Result<WorkspaceEntry, JjError> {
        current_workspace_entry(current_dir)
    }

    fn remove_workspace(
        &self,
        current_dir: &Path,
        options: &WorkspaceRemoveOptions,
    ) -> Result<(), JjError> {
        check_jj_interrupted()?;
        remove_jj_workspace(current_dir, options)
    }

    fn initial_publish_target(
        &self,
        workspace_root: &Path,
    ) -> Result<InitialPublishTarget, JjError> {
        check_jj_interrupted()?;
        JjWorkspace::load_after_working_copy_snapshot(workspace_root)?.initial_publish_target()
    }

    fn prepare_initial_publish_target(
        &self,
        workspace_root: &Path,
        target: &InitialPublishTarget,
    ) -> Result<InitialPublishTarget, JjError> {
        load_jj_workspace(workspace_root.to_path_buf())?.prepare_initial_publish_target(target)
    }

    fn create_repository(
        &self,
        context: &LocalRepositoryContext,
        repository: &GitHubRepository,
    ) -> Result<RepositoryCreation, WorkflowError> {
        self.api_runtime.block_on(async {
            let github =
                OctocrabGitHubClient::from_token_source(&context.token_source, self.environment)?;
            Ok(github.create_repository(repository, true).await?)
        })
    }

    fn bootstrap_origin_main(
        &self,
        workspace_root: &Path,
        remote_url: &str,
        target: &InitialPublishTarget,
    ) -> Result<BootstrapPushOutcome, JjError> {
        load_jj_workspace(workspace_root.to_path_buf())?.bootstrap_origin_main(remote_url, target)
    }

    fn workspace_status(
        &self,
        current_dir: &Path,
        revision: Option<&str>,
        color: bool,
    ) -> Result<WorkspaceStatus, JjError> {
        JjWorkspace::status(current_dir, revision, color)
    }

    fn rewrite_commit_description(
        &self,
        context: &RepositoryContext,
        target_commit_id: &str,
        description: &str,
    ) -> Result<CommitDescriptionRewrite, JjError> {
        load_jj_workspace(context.workspace_root.clone())?
            .rewrite_commit_description(target_commit_id, description)
    }

    fn workspace_facts(
        &self,
        target: &GitSyncTarget<'_>,
        revision: Option<&str>,
    ) -> Result<WorkspaceFacts, JjError> {
        load_jj_workspace_after_snapshot(target.workspace_root)?
            .facts_for_revision(revision, stack_base_policy(target.rebase_strategy))
    }

    fn push_workspace_facts(
        &self,
        context: &RepositoryContext,
        revision: Option<&str>,
    ) -> Result<WorkspaceFacts, JjError> {
        load_current_jj_workspace(context)?.push_facts_for_revision(revision)
    }

    fn working_copy_snapshot(&self, workspace_root: &Path) -> Result<WorkingCopySnapshot, JjError> {
        JjWorkspace::snapshot_working_copy(workspace_root)
    }

    fn run_check_command(
        &self,
        workspace_root: &Path,
        check: &RepoCheckConfig,
    ) -> io::Result<CheckCommandOutput> {
        let output = run_captured_command(workspace_root, &check.command)?;
        Ok(CheckCommandOutput::from_process_status(
            output.status,
            output.output,
        ))
    }

    fn run_hook_command(
        &self,
        workspace_root: &Path,
        hook: &RepoHook,
    ) -> io::Result<HookCommandOutput> {
        let output = run_captured_command(workspace_root, &hook.command)?;
        Ok(HookCommandOutput::from_process_status(
            output.status,
            output.output,
        ))
    }

    fn check_readiness(
        &self,
        context: &RepositoryContext,
        workspace: WorkspaceFacts,
    ) -> Result<CheckReport, WorkflowError> {
        self.api_runtime.block_on(async {
            let github =
                OctocrabGitHubClient::from_token_source(&context.token_source, self.environment)?;

            domain::check_readiness(context, workspace, &github).await
        })
    }

    fn status_workspace_facts(
        &self,
        context: &RepositoryContext,
    ) -> Result<StatusWorkspaceFacts, JjError> {
        load_status_workspace_facts(context)
    }

    fn global_sync_status_workspace_facts(
        &self,
        context: &RepositoryContext,
    ) -> Result<StatusWorkspaceFacts, JjError> {
        load_current_jj_workspace(context)?.global_sync_status_facts()
    }

    fn stack_trunk_status_workspace_facts(
        &self,
        context: &RepositoryContext,
    ) -> Result<StatusWorkspaceFacts, JjError> {
        load_stack_trunk_status_workspace_facts(context)
    }

    fn status_report(
        &self,
        context: &RepositoryContext,
        workspace: StatusWorkspaceFacts,
    ) -> Result<StatusReport, WorkflowError> {
        self.api_runtime.block_on(async {
            let github =
                OctocrabGitHubClient::from_token_source(&context.token_source, self.environment)?;

            domain::status_report(context, workspace, &github).await
        })
    }

    fn stack_trunk_status_report(
        &self,
        context: &RepositoryContext,
        workspace: StatusWorkspaceFacts,
    ) -> Result<RemoteStatusReport, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;

            domain::stack_trunk_status_report(context, workspace, &github).await
        })
    }

    fn remote_status_report(
        &self,
        target: &RemoteStatusTarget,
    ) -> Result<StatusReport, CommandError> {
        let facts = load_remote_status_workspace_facts(target)?;
        self.api_runtime
            .block_on(self.fetch_remote_status_report(target, facts))
    }

    fn repository_fork(
        &self,
        context: &RepositoryContext,
    ) -> Result<Option<RepositoryFork>, WorkflowError> {
        self.api_runtime.block_on(async {
            let github =
                OctocrabGitHubClient::from_token_source(&context.token_source, self.environment)?;
            Ok(github.repository_fork(&context.origin.github).await?)
        })
    }

    fn ensure_git_remote(
        &self,
        context: &RepositoryContext,
        remote: &str,
        expected_url: &str,
        fix: bool,
        setup: bool,
    ) -> Result<GitRemoteUpdate, JjError> {
        let mut workspace = load_jj_workspace(context.workspace_root.clone())?;
        let current_url = workspace
            .git_remotes()?
            .into_iter()
            .find(|configured| configured.name == remote)
            .map(|configured| configured.url);

        let Some(current_url) = current_url else {
            if !setup {
                return Err(JjError::MissingGitRemote {
                    remote: remote.to_owned(),
                });
            }
            workspace.add_git_remote(remote, expected_url)?;
            return Ok(GitRemoteUpdate {
                remote: remote.to_owned(),
                url: expected_url.to_owned(),
                action: GitRemoteUpdateAction::Added,
            });
        };

        if same_remote_target(&current_url, expected_url) {
            return Ok(GitRemoteUpdate {
                remote: remote.to_owned(),
                url: current_url,
                action: GitRemoteUpdateAction::AlreadyConfigured,
            });
        }

        if !fix {
            return Err(JjError::RemoteUrlMismatch {
                remote: remote.to_owned(),
                current_url,
                expected_url: expected_url.to_owned(),
            });
        }

        workspace.set_git_remote_url(remote, expected_url)?;
        Ok(GitRemoteUpdate {
            remote: remote.to_owned(),
            url: expected_url.to_owned(),
            action: GitRemoteUpdateAction::Updated {
                old_url: current_url,
            },
        })
    }

    fn fetch_remote(&self, context: &RepositoryContext, remote: &str) -> Result<(), JjError> {
        load_jj_workspace(context.workspace_root.clone())?.fetch_remote(remote)
    }

    fn fork_sync_branch_plan(
        &self,
        context: &RepositoryContext,
        branch: &str,
        upstream_remote: &str,
        upstream_branch: &str,
    ) -> Result<ForkSyncBranchPlan, JjError> {
        load_jj_workspace(context.workspace_root.clone())?.fork_sync_branch_plan(
            branch,
            upstream_remote,
            upstream_branch,
        )
    }

    fn apply_fork_sync_branch_plan(
        &self,
        context: &RepositoryContext,
        plan: &ForkSyncBranchPlan,
    ) -> Result<ForkSyncBranchOutcome, JjError> {
        load_jj_workspace(context.workspace_root.clone())?.apply_fork_sync_branch_plan(plan)
    }

    fn origin_can_push(&self, context: &RepositoryContext) -> Result<bool, WorkflowError> {
        self.api_runtime.block_on(async {
            let github =
                OctocrabGitHubClient::from_token_source(&context.token_source, self.environment)?;
            let access = github.repository_access(&context.origin.github).await?;
            if !access.can_read {
                return Err(WorkflowError::MissingReadAccess {
                    repository: context.origin.github.slug(),
                });
            }

            Ok(access.can_push)
        })
    }

    fn authenticated_login(&self, token_source: &TokenSource) -> Result<String, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client_for_token_source(token_source)?;
            let user = github.authenticated_user().await?;
            if user.login.is_empty() {
                return Err(WorkflowError::MissingGitHubLogin);
            }

            Ok(user.login)
        })
    }

    fn pull_request_bookmarks(&self, context: &RepositoryContext) -> Result<Vec<String>, JjError> {
        load_jj_workspace(context.workspace_root.clone())?.pull_request_bookmarks()
    }

    fn pull_request_candidate_bookmarks(
        &self,
        workspace_root: &Path,
        selector: Option<&str>,
    ) -> Result<Vec<String>, JjError> {
        load_jj_workspace(workspace_root.to_path_buf())?.pull_request_candidate_bookmarks(selector)
    }

    fn find_authored_open_pull_request_for_head(
        &self,
        context: &RepositoryContext,
        branch: &str,
        author: &str,
    ) -> Result<Option<PullRequestRecord>, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;
            let head = PullRequestHead::same_repository(&context.origin.github.owner, branch);

            Ok(github
                .find_authored_open_pull_request_for_head(&context.origin.github, &head, author)
                .await?)
        })
    }

    fn authored_open_pull_requests(
        &self,
        context: &RepositoryContext,
        author: &str,
    ) -> Result<Vec<PullRequestRecord>, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;
            Ok(github
                .authored_open_pull_requests(&context.origin.github, author)
                .await?)
        })
    }

    fn find_pull_request_for_head(
        &self,
        context: &RepositoryContext,
        branch: &str,
    ) -> Result<Option<PullRequestRecord>, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;
            let head = PullRequestHead::same_repository(&context.origin.github.owner, branch);

            Ok(github
                .find_pull_request_for_head(&context.origin.github, &head)
                .await?)
        })
    }

    fn find_pull_request_by_number(
        &self,
        context: &RepositoryContext,
        number: u64,
    ) -> Result<Option<PullRequestRecord>, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;

            Ok(github
                .find_pull_request_by_number(&context.origin.github, number)
                .await?)
        })
    }

    fn find_pull_requests_by_numbers(
        &self,
        context: &RepositoryContext,
        numbers: &[u64],
    ) -> Result<Vec<PullRequestRecord>, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;

            Ok(github
                .find_pull_requests_by_numbers(&context.origin.github, numbers)
                .await?)
        })
    }

    fn pull_request_statuses(
        &self,
        context: &RepositoryContext,
        numbers: &[u64],
    ) -> Result<Vec<PullRequestStatusRecord>, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;

            PullRequestService::new(
                self.environment,
                &github,
                self.pull_request_fetch_budget.clone(),
            )
            .pull_requests(&context.origin.github, numbers)
            .await
        })
    }

    fn stack_status_fetches(
        &self,
        context: &RepositoryContext,
        numbers: &[u64],
        fetch_trunk: bool,
    ) -> Result<StackStatusFetches, CommandError> {
        self.api_runtime.block_on(async {
            let github = self
                .traced_github_client(context)
                .map_err(WorkflowError::from)?;
            let fetch_statuses = async {
                let started = Instant::now();
                let statuses = if numbers.is_empty() {
                    Vec::new()
                } else {
                    PullRequestService::new(
                        self.environment,
                        &github,
                        self.pull_request_fetch_budget.clone(),
                    )
                    .pull_requests(&context.origin.github, numbers)
                    .await?
                };
                Ok::<_, CommandError>((statuses, duration_us(started.elapsed())))
            };
            let fetch_trunk_status = async {
                if !fetch_trunk {
                    return Ok::<_, CommandError>((None, None));
                }

                let started = Instant::now();
                let workspace = load_stack_trunk_status_workspace_facts(context)?;
                let trunk = domain::stack_trunk_status_report(context, workspace, &github).await?;
                Ok((Some(trunk), Some(duration_us(started.elapsed()))))
            };

            let ((statuses, fetch_github_status_us), (trunk, fetch_trunk_status_us)) =
                tokio::try_join!(fetch_statuses, fetch_trunk_status)?;
            Ok(StackStatusFetches {
                statuses,
                trunk,
                fetch_github_status_us,
                fetch_trunk_status_us,
            })
        })
    }

    fn review_requests(
        &self,
        token_source: &TokenSource,
    ) -> Result<PullRequestReviewRequests, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = OctocrabGitHubClient::from_token_source(token_source, self.environment)?;
            let github = TracedGitHubClient {
                inner: github,
                perf: PerfLog::from_environment(self.environment),
                repo: "review".to_owned(),
                cache: Arc::new(Mutex::new(GitHubFactCache::default())),
                durable_auth_cache: None,
            };
            let inbox = github.review_requests().await?;
            if inbox.viewer.login.is_empty() {
                return Err(WorkflowError::MissingGitHubLogin);
            }
            Ok(inbox)
        })
    }

    fn review_requests_for_repositories(
        &self,
        token_source: &TokenSource,
        repositories: &[GitHubRepository],
    ) -> Result<PullRequestReviewRequests, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = OctocrabGitHubClient::from_token_source(token_source, self.environment)?;
            let github = TracedGitHubClient {
                inner: github,
                perf: PerfLog::from_environment(self.environment),
                repo: "review".to_owned(),
                cache: Arc::new(Mutex::new(GitHubFactCache::default())),
                durable_auth_cache: None,
            };
            let inbox = github
                .review_requests_for_repositories(repositories)
                .await?;
            if inbox.viewer.login.is_empty() {
                return Err(WorkflowError::MissingGitHubLogin);
            }
            Ok(inbox)
        })
    }

    fn github_user_display_names(
        &self,
        token_source: &TokenSource,
        logins: &[String],
    ) -> BTreeMap<String, String> {
        let logins = unique_display_name_logins(logins);
        if logins.is_empty() {
            return BTreeMap::new();
        }

        let now = Utc::now();
        let mut cache = read_github_user_name_cache(self.environment).unwrap_or_default();
        let mut display_names = BTreeMap::new();
        let mut stale_logins = Vec::new();
        for login in logins {
            match cache.fresh_name(&login, now) {
                Some(Some(name)) => {
                    display_names.insert(login, name);
                }
                Some(None) => {}
                None => stale_logins.push(login),
            }
        }

        if stale_logins.is_empty() {
            return display_names;
        }

        let profiles = self.api_runtime.block_on(async {
            let github = OctocrabGitHubClient::from_token_source(token_source, self.environment)?;
            let github = TracedGitHubClient {
                inner: github,
                perf: PerfLog::from_environment(self.environment),
                repo: "users".to_owned(),
                cache: Arc::clone(&self.github_cache),
                durable_auth_cache: None,
            };
            github.user_profiles(&stale_logins).await
        });

        match profiles {
            Ok(profiles) => {
                for profile in profiles {
                    cache.upsert(&profile.login, profile.name.as_deref(), now);
                    if let Some(name) = profile.name {
                        display_names.insert(profile.login, name);
                    }
                }
                let _ = write_github_user_name_cache(self.environment, &cache);
            }
            Err(_) => {
                for login in stale_logins {
                    if let Some(Some(name)) = cache.cached_name(&login) {
                        display_names.insert(login, name);
                    }
                }
            }
        }

        display_names
    }

    fn load_pull_requests(
        &self,
        environment: &RuntimeEnvironment,
        repositories: &BTreeMap<GitHubRepository, Vec<u64>>,
        source: PullRequestLoadSource<'_>,
        progress: &dyn ProgressSink,
    ) -> Result<Vec<LoadedRepositoryPullRequests>, WorkflowError> {
        if repositories.is_empty() {
            return Ok(Vec::new());
        }
        match source {
            PullRequestLoadSource::CachedOnly => {
                load_cached_pull_requests(environment, repositories, |completed, total| {
                    progress.percentage("Loading cached pull request details", completed, total);
                })
            }
            PullRequestLoadSource::Live(token_source) => self.api_runtime.block_on(async {
                let github = self.traced_github_client_for_token_source(token_source)?;
                Ok(PullRequestService::new(
                    environment,
                    &github,
                    self.pull_request_fetch_budget.clone(),
                )
                .load_many(repositories, |completed, total| {
                    progress.percentage("Loading pull request details", completed, total);
                })
                .await)
            }),
        }
    }

    fn open_url(&self, url: &str) -> io::Result<()> {
        open_url_in_browser(url)
    }

    fn live_stack_status(
        &self,
        context: &LocalRepositoryContext,
        scope: StackStatusScope,
    ) -> Result<Option<StackStatusReport>, CommandError> {
        let origin = stack_status_origin_from_local(context.clone())?;
        let metadata = match (&origin, scope) {
            (StackStatusOrigin::GitLab { repository, .. }, StackStatusScope::Mine) => {
                Some(read_origin_stack_metadata(
                    &context.repository_root,
                    &repository.into(),
                    StackMetadataTrust::Verified,
                )?)
            }
            _ => None,
        };
        self.api_runtime
            .block_on(open_stack_requests::load_checkout(
                self,
                &origin,
                scope,
                metadata.as_ref(),
            ))
            .map_err(|message| CommandError::Check { message })
    }

    fn global_stack_status_entries(
        &self,
        repositories: &[WorkRepository],
        request: &StackStatusRequest,
        environment: &RuntimeEnvironment,
        progress: &dyn ProgressSink,
    ) -> Vec<GlobalStackStatusEntry> {
        let parallelism = request.parallelism.max(1);
        let fetch_budget = PullRequestFetchBudget::new(parallelism);
        let discovery = AuthoredPullRequestDiscovery::new();

        self.api_runtime.block_on(async {
            let fetch_budget = &fetch_budget;
            let discovery = &discovery;
            let mut stream = stream::iter(repositories.iter().enumerate().map(
                |(index, repository)| async move {
                    let entry = if request.scope == StackStatusScope::Everyone {
                        production_open_stack_status_entry(repository, environment, self).await
                    } else {
                        production_global_stack_status_entry(
                            repository,
                            environment,
                            self,
                            discovery,
                            fetch_budget,
                        )
                        .await
                    };
                    (index, entry)
                },
            ))
            .buffer_unordered(parallelism);
            let mut completed = 0;
            let mut entries = Vec::new();

            while let Some((index, entry)) = stream.next().await {
                completed += 1;
                progress.percentage("Checking stack status", completed, repositories.len());
                if let Some(entry) = entry {
                    entries.push((index, entry));
                }
            }

            entries.sort_by_key(|(index, _)| *index);
            entries
                .into_iter()
                .map(|(_, entry)| entry)
                .collect::<Vec<_>>()
        })
    }

    fn global_remote_status_entries(
        &self,
        repositories: &[WorkRepository],
        request: &RemoteStatusRequest,
        environment: &RuntimeEnvironment,
        progress: &dyn ProgressSink,
    ) -> Vec<GlobalStatusEntry> {
        let parallelism = request.parallelism.max(1);
        let changed = request.changed;

        self.api_runtime.block_on(async {
            let mut stream = stream::iter(repositories.iter().enumerate().map(
                |(index, repository)| async move {
                    (
                        index,
                        production_global_remote_status_entry(
                            repository,
                            environment,
                            self,
                            changed,
                        )
                        .await,
                    )
                },
            ))
            .buffer_unordered(parallelism);
            let mut completed = 0;
            let mut entries = Vec::new();

            while let Some((index, entry)) = stream.next().await {
                completed += 1;
                progress.percentage("Checking remote status", completed, repositories.len());
                if let Some(entry) = entry {
                    entries.push((index, entry));
                }
            }

            entries.sort_by_key(|(index, _)| *index);
            entries
                .into_iter()
                .map(|(_, entry)| entry)
                .collect::<Vec<_>>()
        })
    }

    fn global_fetch_ready(&self, workspace_root: &Path) -> Result<bool, JjError> {
        load_jj_workspace_after_snapshot(workspace_root)?
            .is_empty_working_copy_child_of_origin_trunk()
    }

    fn fetch_origin_with_options(
        &self,
        target: &GitSyncTarget<'_>,
        options: FetchOptions,
    ) -> Result<FetchOutcome, JjError> {
        let protected_rebase_root_count = options.protected_rebase_roots.len();
        let mut span = PerfLog::from_environment(self.environment).start(
            "jj.fetch_origin",
            [
                perf_attr("repo", &target.slug),
                perf_attr(
                    "workspace_root",
                    target.workspace_root.display().to_string(),
                ),
                perf_attr("pid", u64::from(std::process::id())),
                perf_attr("protected_rebase_root_count", protected_rebase_root_count),
                perf_attr(
                    "protected_rebase_roots",
                    options.protected_rebase_roots.join(","),
                ),
                perf_attr(
                    "rebase_strategy",
                    match target.rebase_strategy {
                        RepoSyncRebaseStrategy::Always => "always",
                        RepoSyncRebaseStrategy::StackGreenPullRequests => {
                            "stack_green_pull_requests"
                        }
                    },
                ),
            ],
        );
        let result = (|| {
            let mut workspace = load_jj_workspace(target.workspace_root)?;
            span.set([perf_attr("jj_workspace", workspace.workspace_name())]);
            let mut trace = |step| record_fetch_trace_step(&mut span, step);
            workspace.fetch_origin_with_options_and_trace(options, &mut trace)
        })();
        if let Ok(fetch) = &result {
            span.set(fetch_outcome_attrs(fetch));
        } else if let Err(error) = &result {
            span.record_error(error);
        }
        span.end();
        result
    }

    fn move_stack(
        &self,
        workspace_root: &Path,
        revisions: &[String],
        target: &StackMoveTarget,
    ) -> Result<StackMoveOutcome, JjError> {
        load_jj_workspace_after_snapshot(workspace_root)?.move_stack(revisions, target.clone())
    }

    fn local_stack_branches(
        &self,
        target: &GitSyncTarget<'_>,
    ) -> Result<Vec<LocalStackBranch>, JjError> {
        load_jj_workspace_after_snapshot(target.workspace_root)?
            .local_stack_branches(stack_base_policy(target.rebase_strategy))
    }

    fn local_stack_branch_facts(
        &self,
        target: &GitSyncTarget<'_>,
    ) -> Result<LocalStackBranchFacts, JjError> {
        load_jj_workspace_after_snapshot(target.workspace_root)?
            .local_stack_branch_facts(stack_base_policy(target.rebase_strategy))
    }

    fn local_bookmark_change_aliases(
        &self,
        workspace_root: &Path,
        bookmarks: &[String],
    ) -> Result<BTreeMap<String, String>, JjError> {
        load_jj_workspace(workspace_root)?.local_bookmark_change_aliases(bookmarks)
    }

    fn local_bookmark_commit_id(
        &self,
        workspace_root: &Path,
        branch: &str,
    ) -> Result<String, JjError> {
        load_jj_workspace_after_snapshot(workspace_root)?.local_bookmark_commit_id(branch)
    }

    fn stack_publish_facts(
        &self,
        target: &GitSyncTarget<'_>,
        selection: &StackPublishSelection,
    ) -> Result<StackPublishFacts, JjError> {
        load_jj_workspace_after_snapshot(target.workspace_root)?
            .stack_publish_facts(selection, stack_base_policy(target.rebase_strategy))
    }

    fn stack_plan_facts(
        &self,
        target: &GitSyncTarget<'_>,
        selection: &StackPlanSelection,
    ) -> Result<StackPlanFacts, JjError> {
        load_jj_workspace_after_snapshot(target.workspace_root)?
            .stack_plan_facts(selection, stack_base_policy(target.rebase_strategy))
    }

    fn ensure_bookmark(
        &self,
        workspace_root: &Path,
        branch: &str,
        target_commit_id: &str,
    ) -> Result<BookmarkUpdate, JjError> {
        load_jj_workspace(workspace_root)?.ensure_bookmark(branch, target_commit_id)
    }

    fn ensure_bookmarks(
        &self,
        workspace_root: &Path,
        targets: &[(String, String)],
    ) -> Result<Vec<BookmarkUpdate>, JjError> {
        load_jj_workspace(workspace_root)?.ensure_bookmarks(targets)
    }

    fn push_bookmark(&self, workspace_root: &Path, branch: &str) -> Result<PushOutcome, JjError> {
        load_jj_workspace(workspace_root)?.push_bookmark(branch)
    }

    fn push_bookmarks_with_metrics(
        &self,
        workspace_root: &Path,
        branches: &[String],
    ) -> Result<PushBookmarksOutcome, JjError> {
        load_jj_workspace(workspace_root)?.push_bookmarks_with_metrics(branches)
    }

    fn advance_trunk_for_sync(
        &self,
        workspace_root: &Path,
    ) -> Result<AdvanceTrunkOutcome, JjError> {
        load_jj_workspace(workspace_root)?.advance_trunk_for_sync()
    }

    fn push_tracked(&self, context: &RepositoryContext) -> Result<TrackedPushOutcome, JjError> {
        load_jj_workspace(context.workspace_root.clone())?.push_tracked_deleted()
    }

    fn changed_files_for_tracked_push(
        &self,
        workspace_root: &Path,
    ) -> Result<Vec<String>, JjError> {
        load_jj_workspace_after_snapshot(workspace_root)?.changed_files_for_tracked_push()
    }

    fn changed_files_for_bookmarks(
        &self,
        context: &RepositoryContext,
        branches: &[String],
    ) -> Result<Vec<String>, JjError> {
        load_jj_workspace(context.workspace_root.clone())?.changed_files_for_bookmarks(branches)
    }

    fn push_syncable_revision(
        &self,
        context: &RepositoryContext,
        revision: Option<&str>,
    ) -> Result<SyncPushOutcome, JjError> {
        let outcome = load_current_jj_workspace(context)?.push_syncable_revision(revision)?;
        record_skipped_pushes(
            self.environment,
            &GitSyncTarget::for_github(context),
            &outcome,
        );
        Ok(outcome)
    }

    fn push_syncable_tracked(
        &self,
        target: &GitSyncTarget<'_>,
    ) -> Result<SyncPushOutcome, JjError> {
        let outcome =
            load_jj_workspace_after_snapshot(target.workspace_root)?.push_syncable_tracked()?;
        record_skipped_pushes(self.environment, target, &outcome);
        Ok(outcome)
    }

    fn push_syncable_tracked_with_metrics(
        &self,
        target: &GitSyncTarget<'_>,
    ) -> Result<SyncPushMetricsOutcome, JjError> {
        let outcome = load_jj_workspace_after_snapshot(target.workspace_root)?
            .push_syncable_tracked_with_metrics()?;
        record_skipped_pushes(self.environment, target, &outcome.outcome);
        Ok(outcome)
    }

    fn gitlab_review_inbox(
        &self,
        unassigned_projects: &[String],
    ) -> Result<crate::gitlab::GitLabReviewInbox, GitLabError> {
        self.api_runtime.block_on(async {
            self.gitlab_client()?
                .incoming_review_inbox(unassigned_projects)
                .await
        })
    }

    fn gitlab_username(&self) -> Result<String, GitLabError> {
        self.api_runtime
            .block_on(async { self.gitlab_client()?.authenticated_username().await })
    }

    fn stack_retirement_target(
        &self,
        local: &LocalRepositoryContext,
        key: &crate::repository::PrActionKey,
        check_dependents: bool,
    ) -> Result<domain::RequestRetirement, CommandError> {
        fn blocked<T>() -> Result<T, CommandError> {
            Err(CommandError::Check {
                message:
                    "Another open request uses this branch; retarget or close that request first."
                        .to_owned(),
            })
        }
        self.api_runtime.block_on(async {
            if key.repository.host == crate::repository::GITLAB_COM {
                let client = self.gitlab_client().map_err(stack_retirement_error)?;
                let target = client
                    .retirement_target(&key.repository.slug, key.number)
                    .await
                    .map_err(stack_retirement_error)?
                    .ok_or_else(|| stack_retirement_error("Merge request not found"))?;
                if check_dependents
                    && target.same_repository
                    && (client
                        .has_open_targeting(&key.repository.slug, &target.branch)
                        .await
                        .map_err(stack_retirement_error)?
                        || client
                            .has_other_open_source(&key.repository.slug, &target.branch, key.number)
                            .await
                            .map_err(stack_retirement_error)?)
                {
                    return blocked();
                }
                Ok(target)
            } else {
                let context = local.clone().into_origin_context()?;
                let client = self
                    .traced_github_client(&context)
                    .map_err(stack_retirement_error)?;
                let target = client
                    .inner
                    .retirement_target(&context.origin.github, key.number)
                    .await
                    .map_err(stack_retirement_error)?;
                if check_dependents
                    && target.same_repository
                    && (client
                        .inner
                        .has_open_targeting(&context.origin.github, &target.branch)
                        .await
                        .map_err(stack_retirement_error)?
                        || client
                            .inner
                            .has_other_open_source(
                                &context.origin.github,
                                &target.branch,
                                key.number,
                            )
                            .await
                            .map_err(stack_retirement_error)?)
                {
                    return blocked();
                }
                Ok(target)
            }
        })
    }

    fn close_stack_request(
        &self,
        local: &LocalRepositoryContext,
        key: &crate::repository::PrActionKey,
    ) -> Result<bool, CommandError> {
        self.api_runtime.block_on(async {
            if key.repository.host == crate::repository::GITLAB_COM {
                self.gitlab_client()
                    .map_err(stack_retirement_error)?
                    .close_stack_request(&key.repository.slug, key.number)
                    .await
                    .map_err(stack_retirement_error)
            } else {
                let context = local.clone().into_origin_context()?;
                self.traced_github_client(&context)
                    .map_err(stack_retirement_error)?
                    .inner
                    .close_stack_request(&context.origin.github, key.number)
                    .await
                    .map_err(stack_retirement_error)
            }
        })
    }

    fn set_github_pull_request_draft_state(
        &self,
        context: &RepositoryContext,
        number: u64,
        draft: bool,
    ) -> Result<bool, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;
            Ok(github
                .inner
                .set_owned_pull_request_draft_state(&context.origin.github, number, draft)
                .await?)
        })
    }

    fn set_gitlab_merge_request_draft_state(
        &self,
        project: &str,
        iid: u64,
        draft: bool,
    ) -> Result<bool, GitLabError> {
        self.api_runtime.block_on(async {
            self.gitlab_client()?
                .set_owned_merge_request_draft_state(project, iid, draft)
                .await
        })
    }

    fn gitlab_reviewer_accounts(
        &self,
        project: &str,
        usernames: &[String],
    ) -> Result<Vec<GitLabReviewer>, GitLabError> {
        self.api_runtime.block_on(async {
            self.gitlab_client()?
                .reviewer_accounts(project, usernames)
                .await
        })
    }

    fn gitlab_open_merge_request(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<Option<GitLabMergeRequest>, GitLabError> {
        self.api_runtime.block_on(async {
            self.gitlab_client()?
                .open_merge_request_for_branch(project, branch)
                .await
        })
    }

    fn gitlab_branch_exists(&self, project: &str, branch: &str) -> Result<bool, GitLabError> {
        self.api_runtime
            .block_on(async { self.gitlab_client()?.branch_exists(project, branch).await })
    }

    fn publish_gitlab_merge_request(
        &self,
        project: &str,
        create: &GitLabMergeRequestCreate,
        existing: Option<GitLabMergeRequest>,
    ) -> Result<(GitLabPublishAction, GitLabMergeRequest), GitLabError> {
        self.api_runtime.block_on(async {
            self.gitlab_client()?
                .publish_merge_request(project, create, existing)
                .await
        })
    }

    fn sync_gitlab_merge_requests(
        &self,
        project: &str,
        bookmarks: &[&PushedBookmarkSummary],
    ) -> GitLabSyncReport {
        self.api_runtime.block_on(async {
            match self.gitlab_client() {
                Ok(api) => domain::sync_gitlab_merge_requests(project, bookmarks, api).await,
                Err(error) => GitLabSyncReport {
                    error: Some(error.to_string()),
                    ..GitLabSyncReport::default()
                },
            }
        })
    }

    fn sync_pull_requests(
        &self,
        context: &RepositoryContext,
        push: &TrackedPushOutcome,
        stack_metadata: &StackMetadata,
    ) -> Result<Vec<PullRequestRecord>, WorkflowError> {
        if push.bookmarks.is_empty() {
            return Ok(Vec::new());
        }

        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;
            domain::sync_pull_requests(context, push, stack_metadata, &github).await
        })
    }

    fn pull_request_plan(
        &self,
        context: &RepositoryContext,
        workspace: WorkspaceFacts,
        task_id: Option<String>,
        labels: Vec<String>,
        readiness: PullRequestReadiness,
    ) -> Result<PullRequestPlan, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;
            let user = github.authenticated_user().await?;
            if user.login.is_empty() {
                return Err(WorkflowError::MissingGitHubLogin);
            }
            domain::pull_request_plan(
                context,
                workspace,
                &github,
                &user.login,
                task_id,
                labels,
                readiness,
            )
            .await
        })
    }

    fn publish_pull_request(
        &self,
        context: &RepositoryContext,
        plan: PullRequestPlan,
        bookmark_update: BookmarkUpdate,
        push: PushOutcome,
        options: PullRequestPublishOptions,
    ) -> Result<PullRequestReport, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;
            domain::publish_pull_request(context, plan, bookmark_update, push, options, &github)
                .await
        })
    }

    fn publish_pull_request_metadata_only(
        &self,
        context: &RepositoryContext,
        plan: PullRequestPlan,
        bookmark_update: BookmarkUpdate,
        push: PushOutcome,
    ) -> Result<PullRequestReport, WorkflowError> {
        self.api_runtime.block_on(async {
            let github = self.traced_github_client(context)?;
            domain::publish_pull_request_metadata_only(
                context,
                plan,
                bookmark_update,
                push,
                &github,
            )
            .await
        })
    }
}

fn open_url_in_browser(url: &str) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        ProcessCommand::new("open").arg(url).spawn()?;
    }
    #[cfg(target_os = "windows")]
    {
        ProcessCommand::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        ProcessCommand::new("xdg-open").arg(url).spawn()?;
    }

    Ok(())
}

enum StackStatusOrigin {
    GitHub(Box<RepositoryContext>),
    GitLab {
        repository: HostedRepository,
        policy: Box<crate::repository::RepoStackStatusConfig>,
    },
}

fn stack_status_origin(
    environment: &RuntimeEnvironment,
) -> Result<StackStatusOrigin, RepositoryError> {
    stack_status_origin_from_local(LocalRepositoryContext::discover(environment)?)
}

fn stack_status_origin_from_local(
    local: LocalRepositoryContext,
) -> Result<StackStatusOrigin, RepositoryError> {
    if let Some(origin) = local
        .resolved_origin()?
        .filter(|origin| origin.repository.provider == LayoutProvider::GitLab)
    {
        let policy = local
            .config
            .repo
            .stack_status_for_slug(&origin.repository.slug());
        return Ok(StackStatusOrigin::GitLab {
            repository: origin.repository,
            policy: Box::new(policy),
        });
    }
    Ok(StackStatusOrigin::GitHub(Box::new(
        local.into_origin_context()?,
    )))
}

fn gitlab_status_project(repository: &HostedRepository) -> Result<String, String> {
    if !repository.supports_gitlab_api() {
        return Err("Merge request stack status currently supports GitLab.com only.".to_owned());
    }
    Ok(repository.slug())
}

async fn production_open_stack_status_entry(
    repository: &WorkRepository,
    environment: &RuntimeEnvironment,
    services: &ProductionServices<'_>,
) -> Option<GlobalStackStatusEntry> {
    let checkout = environment.with_current_dir(&repository.root);
    let local = tokio::task::spawn_blocking(move || LocalRepositoryContext::discover(&checkout))
        .await
        .map_err(|error| format!("open request worker failed: {error}"))
        .and_then(|result| result.map_err(|error| error.to_string()));
    let result = match local {
        Ok(context) => match stack_status_origin_from_local(context) {
            Ok(origin) => open_stack_requests::load_checkout(
                services,
                &origin,
                StackStatusScope::Everyone,
                None,
            )
            .await
            .map(|report| report.expect("everyone always uses the live status loader")),
            Err(error) => Err(error.to_string()),
        },
        Err(error) => Err(error),
    };
    loaded_stack_entry(
        repository,
        display_path(&repository.root, environment),
        result,
    )
}

/// Omits empty checkouts but retains individual loading failures in the repository list.
fn loaded_stack_entry(
    repository: &WorkRepository,
    display_root: String,
    result: Result<StackStatusReport, String>,
) -> Option<GlobalStackStatusEntry> {
    if result.as_ref().is_ok_and(|report| report.rows.is_empty()) {
        return None;
    }
    Some(GlobalStackStatusEntry {
        key: Some(repository.key.clone()),
        root: repository.root.clone(),
        display_root,
        repository: None,
        result,
        local_aliases: BTreeMap::new(),
    })
}

/// Discovers authored requests before deciding whether a repository has a stack to display.
fn stack_status_entry_for_repository(
    repository: &WorkRepository,
    environment: &RuntimeEnvironment,
    discover_authored: impl FnOnce(&RepositoryContext) -> Result<Vec<PullRequestRecord>, String>,
    fetch_statuses: impl FnOnce(
        &RepositoryContext,
        &[u64],
    ) -> Result<Vec<PullRequestStatusRecord>, String>,
    mut resolve_pull_request: impl FnMut(
        &RepositoryContext,
        &str,
    ) -> Result<Option<PullRequestRecord>, String>,
    fetch_trunk: impl FnOnce(&RepositoryContext) -> Result<Option<RemoteStatusReport>, String>,
) -> Option<GlobalStackStatusEntry> {
    let display_root = display_path(&repository.root, environment);
    let repository_environment = environment.with_current_dir(&repository.root);
    let context = match RepositoryContext::discover(&repository_environment) {
        Ok(context) => context,
        Err(error) => {
            return Some(GlobalStackStatusEntry {
                key: Some(repository.key.clone()),
                root: repository.root.clone(),
                display_root,
                repository: None,
                result: Err(error.to_string()),
                local_aliases: BTreeMap::new(),
            });
        }
    };
    let repository_identity = context.origin.github.clone();
    let result = read_origin_stack_metadata(
        &repository.root,
        &repository_identity.clone().into(),
        StackMetadataTrust::Legacy,
    )
    .map_err(|error| error.to_string())
    .and_then(|metadata| {
        let authored = discover_authored(&context)?;
        let discovered =
            discover_stack_status_pull_requests_from_metadata(&metadata, authored, |branch| {
                resolve_pull_request(&context, branch)
            })?;
        let numbers = stack_status_numbers_from_metadata(&metadata, &discovered);
        let statuses = if numbers.is_empty() {
            Vec::new()
        } else {
            fetch_statuses(&context, &numbers)?
        };
        maintained_stack_status_report(
            &context,
            &repository_environment,
            &metadata,
            statuses,
            &discovered,
            || fetch_trunk(&context),
        )
    });
    let result = match result {
        Ok(Some(report)) => Ok(report.into()),
        Ok(None) => return None,
        Err(error) => Err(error),
    };

    Some(GlobalStackStatusEntry {
        key: Some(repository.key.clone()),
        root: repository.root.clone(),
        display_root,
        repository: Some(repository_identity),
        result,
        local_aliases: BTreeMap::new(),
    })
}

async fn production_global_stack_status_entry(
    repository: &WorkRepository,
    environment: &RuntimeEnvironment,
    services: &ProductionServices<'_>,
    discovery: &AuthoredPullRequestDiscovery<TracedGitHubClient<OctocrabGitHubClient>>,
    fetch_budget: &PullRequestFetchBudget,
) -> Option<GlobalStackStatusEntry> {
    let perf = PerfLog::from_environment(services.environment);
    let mut span = perf.start(
        "stack.status.repo",
        [
            perf_attr("repository_key", &repository.key),
            perf_attr("root", repository.root.display().to_string()),
        ],
    );
    let result = production_global_stack_status_entry_traced(
        repository,
        environment,
        services,
        discovery,
        fetch_budget,
        &perf,
        &mut span,
    )
    .await;
    if let Some(entry) = &result {
        span.set([
            perf_attr("has_stack_metadata", entry.result.is_ok()),
            perf_attr(
                "pr_count",
                entry
                    .result
                    .as_ref()
                    .map_or(0, StackStatusReport::status_count),
            ),
        ]);
        if let Err(error) = &entry.result {
            span.record_error(error);
        }
    } else {
        span.set([perf_attr("has_stack_metadata", false)]);
    }
    span.end();
    result
}

async fn production_global_stack_status_entry_traced(
    repository: &WorkRepository,
    environment: &RuntimeEnvironment,
    services: &ProductionServices<'_>,
    discovery: &AuthoredPullRequestDiscovery<TracedGitHubClient<OctocrabGitHubClient>>,
    fetch_budget: &PullRequestFetchBudget,
    perf: &PerfLog,
    span: &mut PerfSpan,
) -> Option<GlobalStackStatusEntry> {
    let display_root = display_path(&repository.root, environment);
    let prepared_result =
        prepare_global_stack_status(repository.root.clone(), environment.clone()).await;
    if let Ok(prepared) = &prepared_result {
        record_global_stack_status_preparation_steps(span, &prepared.metrics);
    }
    let (origin, metadata) = match prepared_result {
        Ok(prepared) => {
            let data = *prepared.data;
            (data.origin, data.metadata)
        }
        Err(error) => {
            return Some(GlobalStackStatusEntry {
                key: Some(repository.key.clone()),
                root: repository.root.clone(),
                display_root,
                repository: None,
                result: Err(error),
                local_aliases: BTreeMap::new(),
            });
        }
    };
    match open_stack_requests::load_checkout(
        services,
        &origin,
        StackStatusScope::Mine,
        Some(&metadata),
    )
    .await
    {
        Ok(None) => {}
        result => {
            return loaded_stack_entry(
                repository,
                display_root,
                result.map(|report| report.expect("live report")),
            )
        }
    }
    let StackStatusOrigin::GitHub(context) = origin else {
        unreachable!("only personal GitHub status uses its stack cache pipeline");
    };
    let token_environment = services.environment;
    let repository_identity = context.origin.github.clone();
    let scope = match discovery
        .scope(&context.token_source, || {
            let github =
                OctocrabGitHubClient::from_token_source(&context.token_source, token_environment)?;
            Ok(TracedGitHubClient {
                inner: github,
                perf: perf.clone(),
                repo: "stack-discovery".to_owned(),
                cache: Arc::new(Mutex::new(GitHubFactCache::default())),
                durable_auth_cache: Some(DurableAuthCache {
                    environment: token_environment.clone(),
                    token_source: context.token_source.clone(),
                }),
            })
        })
        .await
    {
        Ok(scope) => scope,
        Err(error) => {
            return Some(GlobalStackStatusEntry {
                key: Some(repository.key.clone()),
                root: repository.root.clone(),
                display_root,
                repository: Some(repository_identity),
                result: Err(error),
                local_aliases: BTreeMap::new(),
            });
        }
    };
    let github = &scope.github;
    span.set([
        perf_attr("authored_discovery", scope.discovery_mode()),
        perf_attr("repo", repository_identity.slug()),
        perf_attr("metadata_node_count", metadata.nodes.len()),
    ]);
    if scope.can_skip_repository(&repository_identity, !metadata.nodes.is_empty()) {
        span.set([
            perf_attr("skipped_empty_repository", true),
            perf_attr("pr_count", 0_usize),
        ]);
        return None;
    }
    // Keep local fact loading overlapped for cached stacks, but avoid it for empty repositories.
    let load_status_facts = || {
        spawn_global_stack_status_facts_load(
            context.workspace_root.clone(),
            context
                .github_remotes
                .iter()
                .map(|remote| remote.name.clone())
                .collect(),
        )
    };
    let status_facts_task = (!metadata.nodes.is_empty()).then(&load_status_facts);
    let discover_step = span.start_step("discover_pull_requests", Vec::new());
    let discovered_pull_requests = async {
        let mut pull_requests = scope.for_repository(&context.origin.github).await?;
        let authored_branches = pull_requests
            .iter()
            .map(|pr| pr.head_branch.clone())
            .collect::<BTreeSet<_>>();
        for branch in stack_status_missing_pull_request_branches_from_metadata(&metadata) {
            if authored_branches.contains(&branch) {
                continue;
            }
            let head = PullRequestHead::same_repository(&context.origin.github.owner, &branch);
            if let Some(pull_request) = github
                .find_pull_request_for_head(&context.origin.github, &head)
                .await
                .map_err(WorkflowError::from)
                .map_err(CommandError::from)
                .map_err(|error| error.to_string())?
            {
                pull_requests.push(pull_request);
            }
        }
        Ok::<_, String>(pull_requests)
    }
    .await;
    let discover_attrs = discovered_pull_requests
        .as_ref()
        .map(|pull_requests| vec![perf_attr("discovered_pr_count", pull_requests.len())])
        .unwrap_or_default();
    span.finish_step(
        discover_step,
        discover_attrs,
        discovered_pull_requests.as_ref().err(),
    );
    let numbers = discovered_pull_requests
        .as_ref()
        .map(|pull_requests| stack_status_numbers_from_metadata(&metadata, pull_requests))
        .unwrap_or_else(|_| stack_status_numbers_from_metadata(&metadata, &[]));
    span.set([
        perf_attr("repo", repository_identity.slug()),
        perf_attr("metadata_node_count", metadata.nodes.len()),
        perf_attr("pr_count", numbers.len()),
    ]);

    if metadata.nodes.is_empty() && discovered_pull_requests.as_ref().is_ok_and(Vec::is_empty) {
        span.set([perf_attr("skipped_empty_repository", true)]);
        return None;
    }
    let status_facts_task = status_facts_task.unwrap_or_else(load_status_facts);
    let fetch_statuses = async {
        let started = Instant::now();
        let result = if numbers.is_empty() {
            Ok(Vec::new())
        } else {
            PullRequestService::new(token_environment, github, fetch_budget.clone())
                .pull_requests(&context.origin.github, &numbers)
                .await
                .map_err(CommandError::from)
                .map_err(|error| error.to_string())
        };
        (result, duration_us(started.elapsed()))
    };
    let fetch_trunk = async {
        let started = Instant::now();
        let status_facts_result = await_global_stack_status_facts_load(status_facts_task).await;
        let status_facts_metrics = status_facts_result
            .as_ref()
            .ok()
            .map(|facts| facts.metrics.clone());
        let result = match status_facts_result {
            Ok(status_facts) => {
                domain::stack_trunk_status_report(&context, status_facts.status_workspace, github)
                    .await
                    .map(Some)
                    .map_err(CommandError::from)
                    .map_err(|error| error.to_string())
            }
            Err(error) => Err(error),
        };
        (result, duration_us(started.elapsed()), status_facts_metrics)
    };
    let (
        (statuses_result, fetch_github_status_us),
        (trunk_result, fetch_trunk_status_us, status_facts_metrics),
    ) = tokio::join!(fetch_statuses, fetch_trunk);

    if !numbers.is_empty() {
        span.record_step_us(
            "fetch_github_status",
            fetch_github_status_us,
            [
                perf_attr("pr_count", numbers.len()),
                perf_attr(
                    "status_count",
                    statuses_result
                        .as_ref()
                        .map_or(0, |statuses| statuses.len()),
                ),
            ],
            statuses_result.as_ref().err(),
        );
    }
    if let Some(metrics) = &status_facts_metrics {
        record_global_stack_status_facts_steps(span, metrics);
    }
    span.record_step_us(
        "fetch_trunk_status",
        fetch_trunk_status_us,
        stack_trunk_status_attrs(trunk_result.as_ref().ok().and_then(Option::as_ref)),
        trunk_result.as_ref().err(),
    );

    let result = match discovered_pull_requests
        .and_then(|discovered| statuses_result.map(|statuses| (discovered, statuses)))
    {
        Ok((discovered, statuses)) => {
            let maintain_step = span.start_step(
                "maintain_stack_metadata",
                [perf_attr("status_count", statuses.len())],
            );
            let maintained = maintain_stack_status_metadata(
                &context,
                token_environment,
                &metadata,
                &statuses,
                &discovered,
            );
            span.finish_step(
                maintain_step,
                maintained
                    .as_ref()
                    .map(|metadata| {
                        vec![perf_attr(
                            "metadata_node_count",
                            metadata.as_ref().map_or(0, |metadata| metadata.nodes.len()),
                        )]
                    })
                    .unwrap_or_default(),
                maintained.as_ref().err(),
            );
            match maintained {
                Ok(Some(maintained)) => match trunk_result {
                    Ok(trunk) => {
                        let snapshot = PullRequestStackSnapshot::from_metadata(
                            &maintained,
                            &[],
                            &[],
                            PullRequestStackSelection::default(),
                        );
                        Ok(Some(domain::pull_request_stack_status_report(
                            &context, snapshot, statuses, trunk,
                        )))
                    }
                    Err(error) => Err(error),
                },
                Ok(None) => return None,
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    let result = match result {
        Ok(Some(report)) => Ok(report.into()),
        Ok(None) => return None,
        Err(error) => Err(error),
    };

    Some(GlobalStackStatusEntry {
        key: Some(repository.key.clone()),
        root: repository.root.clone(),
        display_root,
        repository: Some(repository_identity),
        result,
        local_aliases: BTreeMap::new(),
    })
}

struct GlobalStackStatusPreparation {
    data: Box<GlobalStackStatusPreparationData>,
    metrics: GlobalStackStatusPreparationMetrics,
}

struct GlobalStackStatusPreparationData {
    origin: StackStatusOrigin,
    metadata: StackMetadata,
}

struct GlobalStackStatusFactsLoad {
    status_workspace: StatusWorkspaceFacts,
    metrics: GlobalStackStatusFactsMetrics,
}

#[derive(Debug, Clone, Default)]
struct GlobalStackStatusPreparationMetrics {
    metadata_node_count: usize,
    read_stack_metadata_us: u64,
    discover_repository_context_us: u64,
}

#[derive(Debug, Clone, Default)]
struct GlobalStackStatusFactsMetrics {
    load_jj_workspace_us: u64,
    load_status_facts_us: u64,
    status_facts: StatusWorkspaceMetrics,
}

/// Loads repository context even without cached metadata so authored discovery can seed the stack.
async fn prepare_global_stack_status(
    root: PathBuf,
    environment: RuntimeEnvironment,
) -> Result<GlobalStackStatusPreparation, String> {
    tokio::task::spawn_blocking(move || {
        let mut metrics = GlobalStackStatusPreparationMetrics::default();
        let environment = environment.with_current_dir(&root);
        let origin = measure_global_stack_status_preparation_step(
            &mut metrics.discover_repository_context_us,
            || stack_status_origin(&environment).map_err(|error| error.to_string()),
        )?;
        let metadata = measure_global_stack_status_preparation_step(
            &mut metrics.read_stack_metadata_us,
            || {
                let (repository, trust) = match &origin {
                    StackStatusOrigin::GitHub(context) => (
                        context.origin.github.clone().into(),
                        StackMetadataTrust::Legacy,
                    ),
                    StackStatusOrigin::GitLab { repository, .. } => {
                        (repository.into(), StackMetadataTrust::Verified)
                    }
                };
                read_origin_stack_metadata(&root, &repository, trust)
                    .map_err(|error| error.to_string())
            },
        )?;
        metrics.metadata_node_count = metadata.nodes.len();
        Ok(GlobalStackStatusPreparation {
            data: Box::new(GlobalStackStatusPreparationData { origin, metadata }),
            metrics,
        })
    })
    .await
    .map_err(|error| format!("stack status worker failed: {error}"))?
}

fn spawn_global_stack_status_facts_load(
    workspace_root: PathBuf,
    remote_names: Vec<String>,
) -> tokio::task::JoinHandle<Result<GlobalStackStatusFactsLoad, String>> {
    tokio::task::spawn_blocking(move || {
        let mut metrics = GlobalStackStatusFactsMetrics::default();
        let workspace = measure_global_stack_status_preparation_step(
            &mut metrics.load_jj_workspace_us,
            || {
                JjWorkspace::load_after_working_copy_snapshot(workspace_root)
                    .map_err(CommandError::from)
                    .map_err(|error| error.to_string())
            },
        )?;
        let status_facts = measure_global_stack_status_preparation_step(
            &mut metrics.load_status_facts_us,
            || {
                workspace
                    .stack_trunk_status_facts_with_metrics(remote_names.iter().map(String::as_str))
                    .map_err(CommandError::from)
                    .map_err(|error| error.to_string())
            },
        )?;
        metrics.status_facts = status_facts.metrics;
        Ok(GlobalStackStatusFactsLoad {
            status_workspace: status_facts.facts,
            metrics,
        })
    })
}

async fn await_global_stack_status_facts_load(
    task: tokio::task::JoinHandle<Result<GlobalStackStatusFactsLoad, String>>,
) -> Result<GlobalStackStatusFactsLoad, String> {
    task.await
        .map_err(|error| format!("stack status worker failed: {error}"))?
}

fn measure_global_stack_status_preparation_step<T>(
    duration_slot_us: &mut u64,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let started = Instant::now();
    let result = operation();
    *duration_slot_us = duration_us(started.elapsed());
    result
}

fn record_global_stack_status_preparation_steps(
    span: &mut PerfSpan,
    metrics: &GlobalStackStatusPreparationMetrics,
) {
    record_successful_step(
        span,
        "read_stack_metadata",
        metrics.read_stack_metadata_us,
        [perf_attr(
            "metadata_node_count",
            metrics.metadata_node_count,
        )],
    );
    if metrics.metadata_node_count == 0 {
        return;
    }
    record_successful_step(
        span,
        "discover_repository_context",
        metrics.discover_repository_context_us,
        Vec::new(),
    );
}

fn stack_trunk_status_attrs(trunk: Option<&RemoteStatusReport>) -> Vec<PerfAttr> {
    trunk
        .map(|trunk| {
            vec![
                perf_attr("state", trunk.comparison.github_label()),
                perf_attr("counts_exact", trunk.comparison.counts_exact),
                perf_attr("local_ahead_by", trunk.local_ahead_by),
                perf_attr("github_ahead_by", trunk.comparison.remote_ahead_by),
                perf_attr("github_behind_by", trunk.comparison.remote_behind_by),
            ]
        })
        .unwrap_or_default()
}

fn record_global_stack_status_facts_steps(
    span: &mut PerfSpan,
    metrics: &GlobalStackStatusFactsMetrics,
) {
    record_successful_step(
        span,
        "load_jj_workspace",
        metrics.load_jj_workspace_us,
        Vec::new(),
    );
    record_successful_step(
        span,
        "load_status_facts",
        metrics.load_status_facts_us,
        [perf_attr(
            "remote_count",
            metrics.status_facts.remotes.len(),
        )],
    );
    record_successful_step(
        span,
        "status_facts.current_commit",
        metrics.status_facts.current_commit_us,
        Vec::new(),
    );
    for remote in &metrics.status_facts.remotes {
        let attrs = || {
            vec![
                perf_attr("remote", &remote.remote),
                perf_attr("branch", &remote.branch),
                perf_attr("stack_path_len", remote.stack_path_len),
                perf_attr("non_empty_count", remote.non_empty_count),
                perf_attr("fast_path", remote.trunk.fast_path),
                perf_attr(
                    "preferred_branch_check_count",
                    remote.trunk.preferred_branch_check_count,
                ),
                perf_attr("remote_bookmark_count", remote.trunk.remote_bookmark_count),
                perf_attr("normal_bookmark_count", remote.trunk.normal_bookmark_count),
                perf_attr(
                    "conflicted_bookmark_count",
                    remote.trunk.conflicted_bookmark_count,
                ),
                perf_attr("ancestor_check_count", remote.trunk.ancestor_check_count),
                perf_attr("candidate_count", remote.trunk.candidate_count),
            ]
        };
        record_successful_step(
            span,
            "status_facts.resolve_trunk",
            remote.resolve_trunk_us,
            attrs(),
        );
        record_successful_step(
            span,
            "status_facts.resolve_trunk.scan_remote_bookmarks",
            remote.trunk.scan_remote_bookmarks_us,
            attrs(),
        );
        record_successful_step(
            span,
            "status_facts.resolve_trunk.select_candidate",
            remote.trunk.select_candidate_us,
            attrs(),
        );
        record_successful_step(
            span,
            "status_facts.resolve_trunk.load_commit",
            remote.trunk.load_trunk_commit_us,
            attrs(),
        );
        record_successful_step(
            span,
            "status_facts.linear_stack_path",
            remote.linear_stack_path_us,
            attrs(),
        );
        record_successful_step(
            span,
            "status_facts.count_non_empty_commits",
            remote.count_non_empty_commits_us,
            attrs(),
        );
    }
}

fn record_successful_step(
    span: &mut PerfSpan,
    name: &str,
    duration_us: u64,
    attrs: impl IntoIterator<Item = PerfAttr>,
) {
    span.record_step_us(name, duration_us, attrs, Option::<&String>::None);
}

fn duration_us(duration: Duration) -> u64 {
    duration.as_micros().try_into().unwrap_or(u64::MAX)
}

fn maintained_stack_status_report(
    context: &RepositoryContext,
    environment: &RuntimeEnvironment,
    metadata: &StackMetadata,
    statuses: Vec<PullRequestStatusRecord>,
    discovered_pull_requests: &[PullRequestRecord],
    fetch_trunk: impl FnOnce() -> Result<Option<RemoteStatusReport>, String>,
) -> Result<Option<PullRequestStackStatusReport>, String> {
    let Some(maintained) = maintain_stack_status_metadata(
        context,
        environment,
        metadata,
        &statuses,
        discovered_pull_requests,
    )?
    else {
        return Ok(None);
    };

    let trunk = fetch_trunk()?;
    let snapshot = PullRequestStackSnapshot::from_metadata(
        &maintained,
        &[],
        &[],
        PullRequestStackSelection::default(),
    );
    Ok(Some(domain::pull_request_stack_status_report(
        context, snapshot, statuses, trunk,
    )))
}

fn maintain_stack_status_metadata(
    context: &RepositoryContext,
    environment: &RuntimeEnvironment,
    metadata: &StackMetadata,
    statuses: &[PullRequestStatusRecord],
    discovered_pull_requests: &[PullRequestRecord],
) -> Result<Option<StackMetadata>, String> {
    let maintained = StackStatusMetadataMaintainer::new(context, environment)
        .maintain(metadata, statuses, discovered_pull_requests)
        .map_err(|error| error.to_string())?
        .metadata;
    if maintained.nodes.is_empty() {
        return Ok(None);
    }

    Ok(Some(maintained))
}

fn stack_status_numbers_from_metadata(
    metadata: &StackMetadata,
    discovered_pull_requests: &[PullRequestRecord],
) -> Vec<u64> {
    let mut seen = BTreeSet::new();
    metadata
        .nodes
        .iter()
        .filter_map(|node| node.pull_request)
        .chain(
            discovered_pull_requests
                .iter()
                .map(|pull_request| pull_request.number),
        )
        .filter(|number| seen.insert(*number))
        .collect()
}

/// Supplements authored search results with unresolved cached branches without repeating head lookups.
fn discover_stack_status_pull_requests_from_metadata(
    metadata: &StackMetadata,
    mut pull_requests: Vec<PullRequestRecord>,
    mut resolve_pull_request: impl FnMut(&str) -> Result<Option<PullRequestRecord>, String>,
) -> Result<Vec<PullRequestRecord>, String> {
    let authored_branches = pull_requests
        .iter()
        .map(|pr| pr.head_branch.clone())
        .collect::<BTreeSet<_>>();
    for branch in stack_status_missing_pull_request_branches_from_metadata(metadata) {
        if authored_branches.contains(&branch) {
            continue;
        }
        if let Some(pull_request) = resolve_pull_request(&branch)? {
            pull_requests.push(pull_request);
        }
    }
    Ok(pull_requests)
}

fn stack_status_missing_pull_request_branches_from_metadata(
    metadata: &StackMetadata,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    metadata
        .nodes
        .iter()
        .filter(|node| node.pull_request.is_none())
        .map(|node| node.branch.as_str())
        .filter(|branch| seen.insert((*branch).to_owned()))
        .map(str::to_owned)
        .collect()
}

async fn production_global_remote_status_entry(
    repository: &WorkRepository,
    environment: &RuntimeEnvironment,
    services: &ProductionServices<'_>,
    changed: bool,
) -> Option<GlobalStatusEntry> {
    let display_root = display_path(&repository.root, environment);
    let prepared =
        prepare_global_remote_status(environment.with_current_dir(&repository.root)).await;
    let (repository_identity, result) = match prepared {
        Ok((target, workspace)) => {
            let result = services
                .fetch_remote_status_report(&target, workspace)
                .await
                .map_err(|error| error.to_string());
            (Some(target.repository()), result)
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
    environment: RuntimeEnvironment,
) -> Result<(RemoteStatusTarget, StatusWorkspaceFacts), String> {
    tokio::task::spawn_blocking(move || {
        let result: Result<_, CommandError> = (|| {
            let target = RemoteStatusTarget::discover(&environment)?;
            let workspace = load_remote_status_workspace_facts(&target)?;
            Ok((target, workspace))
        })();

        result.map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| format!("status worker failed: {error}"))?
}

pub(super) fn same_remote_target(left: &str, right: &str) -> bool {
    if let (Ok(left), Ok(right)) = (
        GitHubRepository::parse(left),
        GitHubRepository::parse(right),
    ) {
        return left == right;
    }

    normalize_remote_url(left) == normalize_remote_url(right)
}

fn normalize_remote_url(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::{PullRequestAutoMergeStatus, PullRequestMergeStatus};
    use std::sync::atomic::{AtomicUsize, Ordering};

    mod authored_pull_requests;
    mod parallel_pull_requests;
    mod refresh_batches;
    use parallel_pull_requests::RequestProbe;

    #[derive(Default)]
    struct CountingGitHubCalls {
        authenticated_user: AtomicUsize,
        authored_pull_request_inventory: AtomicUsize,
        authored_open_pull_requests: AtomicUsize,
        repository_access: AtomicUsize,
        find_open_pull_request: AtomicUsize,
        find_pull_request_by_number: AtomicUsize,
        pull_request_update_summaries: AtomicUsize,
        pull_request_statuses: AtomicUsize,
        update_pull_request: AtomicUsize,
    }

    #[derive(Clone, Default)]
    struct CountingGitHub {
        calls: Arc<CountingGitHubCalls>,
        statuses: Arc<Mutex<Vec<PullRequestStatusRecord>>>,
        update_summaries: Arc<Mutex<Vec<PullRequestUpdateSummary>>>,
        status_requests: Arc<Mutex<Vec<Vec<u64>>>>,
        status_failure_number: Arc<Mutex<Option<u64>>>,
        repository_statuses: Arc<Mutex<BTreeMap<GitHubRepository, Vec<PullRequestStatusRecord>>>>,
        request_probe: Option<Arc<RequestProbe>>,
        inventory: Arc<Mutex<Option<AuthoredPullRequestInventory>>>,
        inventory_gate: Option<Arc<tokio::sync::Semaphore>>,
        authored: Arc<Mutex<BTreeMap<GitHubRepository, Vec<PullRequestRecord>>>>,
        authored_error: Option<&'static str>,
    }

    #[async_trait::async_trait]
    impl GitHubClient for CountingGitHub {
        async fn authenticated_user(&self) -> Result<AuthenticatedUser, GitHubError> {
            self.calls
                .authenticated_user
                .fetch_add(1, Ordering::Relaxed);
            Ok(AuthenticatedUser {
                login: "example-user".to_owned(),
            })
        }

        async fn authored_pull_request_inventory(
            &self,
        ) -> Result<AuthoredPullRequestInventory, GitHubError> {
            self.calls
                .authored_pull_request_inventory
                .fetch_add(1, Ordering::Relaxed);
            if let Some(gate) = &self.inventory_gate {
                gate.acquire().await.unwrap().forget();
            }
            self.inventory
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| GitHubError::GraphQl {
                    operation: "load authored pull request inventory",
                    message: "bulk result unavailable or incomplete".to_owned(),
                })
        }

        async fn authored_open_pull_requests(
            &self,
            repository: &GitHubRepository,
            _author: &str,
        ) -> Result<Vec<PullRequestRecord>, GitHubError> {
            self.calls
                .authored_open_pull_requests
                .fetch_add(1, Ordering::Relaxed);
            if let Some(message) = self.authored_error {
                return Err(GitHubError::GraphQl {
                    operation: "search authored open pull requests",
                    message: message.to_owned(),
                });
            }
            Ok(self
                .authored
                .lock()
                .unwrap()
                .get(repository)
                .cloned()
                .unwrap_or_default())
        }

        async fn repository_access(
            &self,
            repository: &GitHubRepository,
        ) -> Result<RepositoryAccess, GitHubError> {
            self.calls.repository_access.fetch_add(1, Ordering::Relaxed);
            Ok(RepositoryAccess {
                repository: repository.clone(),
                default_branch: Some("main".to_owned()),
                can_read: true,
                can_push: true,
                can_admin: false,
            })
        }

        async fn repository_fork(
            &self,
            _repository: &GitHubRepository,
        ) -> Result<Option<RepositoryFork>, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn create_repository(
            &self,
            _repository: &GitHubRepository,
            _private: bool,
        ) -> Result<RepositoryCreation, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn branch_head_sha(
            &self,
            _repository: &GitHubRepository,
            _branch: &str,
        ) -> Result<String, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn compare_commits(
            &self,
            _repository: &GitHubRepository,
            _base: &str,
            _head: &str,
        ) -> Result<CommitComparison, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn find_authored_open_pull_request_for_head(
            &self,
            _repository: &GitHubRepository,
            _head: &PullRequestHead,
            _author: &str,
        ) -> Result<Option<PullRequestRecord>, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn find_open_pull_request(
            &self,
            repository: &GitHubRepository,
            head: &PullRequestHead,
        ) -> Result<Option<PullRequestRecord>, GitHubError> {
            self.calls
                .find_open_pull_request
                .fetch_add(1, Ordering::Relaxed);
            Ok(Some(test_pull_request(repository, 7, &head.branch, "main")))
        }

        async fn find_pull_request_for_head(
            &self,
            _repository: &GitHubRepository,
            _head: &PullRequestHead,
        ) -> Result<Option<PullRequestRecord>, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn find_pull_request_by_number(
            &self,
            repository: &GitHubRepository,
            number: u64,
        ) -> Result<Option<PullRequestRecord>, GitHubError> {
            self.calls
                .find_pull_request_by_number
                .fetch_add(1, Ordering::Relaxed);
            Ok(Some(test_pull_request(
                repository,
                number,
                "topic/root",
                "main",
            )))
        }

        async fn pull_request_update_summaries(
            &self,
            repository: &GitHubRepository,
            numbers: &[u64],
        ) -> Result<Vec<PullRequestUpdateSummary>, GitHubError> {
            let _request = match &self.request_probe {
                Some(probe) => Some(probe.begin(repository, "summary").await),
                None => None,
            };
            self.calls
                .pull_request_update_summaries
                .fetch_add(1, Ordering::Relaxed);
            Ok(self
                .update_summaries
                .lock()
                .expect("update summary fixture lock")
                .iter()
                .filter(|summary| numbers.contains(&summary.number))
                .cloned()
                .collect())
        }

        async fn pull_request_statuses(
            &self,
            repository: &GitHubRepository,
            numbers: &[u64],
        ) -> Result<Vec<PullRequestStatusRecord>, GitHubError> {
            let _request = match &self.request_probe {
                Some(probe) => Some(probe.begin(repository, "details").await),
                None => None,
            };
            self.calls
                .pull_request_statuses
                .fetch_add(1, Ordering::Relaxed);
            self.status_requests.lock().unwrap().push(numbers.to_vec());
            if self
                .status_failure_number
                .lock()
                .unwrap()
                .is_some_and(|number| numbers.contains(&number))
            {
                return Err(GitHubError::Timeout {
                    operation: "load pull request statuses",
                    timeout_ms: 15_000,
                });
            }
            let statuses = self
                .repository_statuses
                .lock()
                .unwrap()
                .get(repository)
                .cloned()
                .unwrap_or_else(|| self.statuses.lock().expect("status fixture lock").clone());
            Ok(numbers
                .iter()
                .filter_map(|number| statuses.iter().find(|status| status.number == *number))
                .cloned()
                .collect())
        }

        async fn create_pull_request(
            &self,
            _repository: &GitHubRepository,
            _request: PullRequestCreate,
        ) -> Result<PullRequestRecord, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn update_pull_request(
            &self,
            repository: &GitHubRepository,
            number: u64,
            request: PullRequestUpdate,
        ) -> Result<PullRequestRecord, GitHubError> {
            self.calls
                .update_pull_request
                .fetch_add(1, Ordering::Relaxed);
            let mut pull_request = test_pull_request(repository, number, "topic/root", "main");
            if let Some(title) = request.title {
                pull_request.title = title;
            }
            if let Some(body) = request.body {
                pull_request.body = Some(body);
            }
            if let Some(base) = request.base {
                pull_request.base_branch = base;
            }
            Ok(pull_request)
        }

        async fn mark_pull_request_ready(
            &self,
            _repository: &GitHubRepository,
            _number: u64,
        ) -> Result<PullRequestRecord, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn convert_pull_request_to_draft(
            &self,
            _repository: &GitHubRepository,
            _number: u64,
        ) -> Result<PullRequestRecord, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn pull_request_labels(
            &self,
            _repository: &GitHubRepository,
            _number: u64,
        ) -> Result<Vec<String>, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn add_labels(
            &self,
            _repository: &GitHubRepository,
            _number: u64,
            _labels: Vec<String>,
        ) -> Result<LabelApplyResult, GitHubError> {
            unimplemented!("unused in this test")
        }

        async fn sync_reviewers(
            &self,
            _repository: &GitHubRepository,
            _number: u64,
            _desired: ReviewerSelection,
        ) -> Result<ReviewerSyncResult, GitHubError> {
            unimplemented!("unused in this test")
        }
    }

    #[test]
    fn compare_commits_perf_attrs_include_result_state() {
        let attrs = compare_commits_result_attrs(&CommitComparison {
            status: ComparisonStatus::Diverged,
            ahead_by: 3,
            behind_by: 5,
        });

        assert_eq!(
            attrs,
            vec![
                perf_attr("comparison_status", "diverged"),
                perf_attr("ahead_by", 3_i64),
                perf_attr("behind_by", 5_i64),
                perf_attr("identical", false),
            ]
        );
    }

    #[test]
    fn github_request_with_timeout_fails_slow_operations() {
        let runtime = test_github_runtime();

        let result = runtime.block_on(github_request_with_timeout(
            "test slow operation",
            Duration::from_millis(1),
            async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                Ok::<_, GitHubError>(())
            },
        ));

        assert!(matches!(
            result,
            Err(GitHubError::Timeout {
                operation: "test slow operation",
                timeout_ms: 1,
            })
        ));
    }

    #[test]
    fn pull_request_service_loads_records_with_history() {
        // Verifies: the PR service returns current snapshot data with derived history context.
        let temp = tempfile::tempdir().expect("create temp home");
        let environment = RuntimeEnvironment::new(
            temp.path(),
            [("HOME".to_owned(), temp.path().display().to_string())],
        );
        let github = CountingGitHub::default();
        let repository = GitHubRepository {
            owner: "example-owner".to_owned(),
            name: "api-alpha".to_owned(),
        };
        *github.statuses.lock().expect("status fixture lock") =
            vec![test_pull_request_status(12, "Example review")];
        let service =
            PullRequestService::new(&environment, &github, PullRequestFetchBudget::default());
        let runtime = test_github_runtime();

        let loaded = runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("pull requests with history load");

        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].status.title, "Example review");
        assert_eq!(loaded[0].history[0].kind, "first_seen");
        assert!(loaded[0].actions.is_empty());
        assert_eq!(
            github.calls.pull_request_statuses.load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn pull_request_service_skips_deep_fetch_for_unchanged_summaries() {
        // Verifies: matching GitHub updatedAt summaries reuse the local snapshot payload.
        let temp = tempfile::tempdir().expect("create temp home");
        let environment = RuntimeEnvironment::new(
            temp.path(),
            [("HOME".to_owned(), temp.path().display().to_string())],
        );
        let github = CountingGitHub::default();
        let repository = GitHubRepository {
            owner: "example-owner".to_owned(),
            name: "api-alpha".to_owned(),
        };
        *github
            .update_summaries
            .lock()
            .expect("summary fixture lock") = vec![PullRequestUpdateSummary {
            number: 12,
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
            latest_commit_oid: Some("commit-12".to_owned()),
            checks: Vec::new(),
            review_refresh_key: "unchanged-reviews".to_owned(),
        }];
        *github.statuses.lock().expect("status fixture lock") =
            vec![test_pull_request_status(12, "Cached review")];
        let service =
            PullRequestService::new(&environment, &github, PullRequestFetchBudget::default());
        let runtime = test_github_runtime();

        let first = runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("first PR load fetches details");
        *github.statuses.lock().expect("status fixture lock") =
            vec![test_pull_request_status(12, "Should not be fetched")];
        let second = runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("second PR load reuses store");

        assert_eq!(first[0].status.title, "Cached review");
        assert_eq!(second[0].status.title, "Cached review");
        assert_eq!(
            github
                .calls
                .pull_request_update_summaries
                .load(Ordering::Relaxed),
            2
        );
        assert_eq!(
            github.calls.pull_request_statuses.load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn pull_request_service_refetches_reviews_without_updated_at_head_or_check_changes() {
        let temp = tempfile::tempdir().expect("create temp home");
        let environment = RuntimeEnvironment::new(
            temp.path(),
            [("HOME".to_owned(), temp.path().display().to_string())],
        );
        let repository = GitHubRepository {
            owner: "Faire".to_owned(),
            name: "backend".to_owned(),
        };
        let github = CountingGitHub::default();
        let mut status = test_pull_request_status(300560, "Already approved by a peer");
        status.review_status = PullRequestReviewStatus::Approved;
        status.approved_reviewers = vec!["peer".to_owned()];
        status.requested_reviewers = ReviewerSelection::new(["viewer"], Vec::<String>::new());
        let mut summary = PullRequestUpdateSummary {
            number: status.number,
            updated_at: "2026-09-24T21:10:47Z".to_owned(),
            latest_commit_oid: status.latest_commit_oid.clone(),
            checks: status.checks.clone(),
            review_refresh_key: status.review_refresh_key.clone().unwrap(),
        };
        *github.update_summaries.lock().unwrap() = vec![summary.clone()];
        *github.statuses.lock().unwrap() = vec![status.clone()];
        let service =
            PullRequestService::new(&environment, &github, PullRequestFetchBudget::default());
        let runtime = test_github_runtime();
        runtime
            .block_on(service.pull_requests_with_history(&repository, &[status.number]))
            .unwrap();

        for (index, change) in ["approved", "dismissed", "requested", "commented"]
            .into_iter()
            .enumerate()
        {
            match change {
                "approved" => {
                    status.requested_reviewers = ReviewerSelection::default();
                    status.approved_reviewers.push("viewer".to_owned());
                }
                "dismissed" => {
                    status
                        .approved_reviewers
                        .retain(|reviewer| reviewer != "viewer");
                    status.dismissed_reviewers.push("viewer".to_owned());
                }
                "requested" => {
                    status.requested_reviewers =
                        ReviewerSelection::new(["viewer"], Vec::<String>::new())
                }
                "commented" => {
                    status.requested_reviewers = ReviewerSelection::default();
                    status.dismissed_reviewers.clear();
                    status.commented_reviewers.push("viewer".to_owned());
                }
                _ => unreachable!(),
            }
            // Only individual review facts change; overall approval remains satisfied by the peer.
            summary.review_refresh_key = change.to_owned();
            status.review_refresh_key = Some(summary.review_refresh_key.clone());
            *github.update_summaries.lock().unwrap() = vec![summary.clone()];
            *github.statuses.lock().unwrap() = vec![status.clone()];
            for _ in 0..2 {
                let loaded = runtime
                    .block_on(service.pull_requests_with_history(&repository, &[status.number]))
                    .unwrap();
                assert_eq!(loaded[0].status, status);
                if change == "approved" {
                    assert_eq!(
                        crate::domain::review_request_state(&loaded[0].status, "viewer"),
                        crate::domain::ReviewRequestState::Approved
                    );
                    assert!(loaded[0]
                        .history
                        .iter()
                        .any(|event| event.kind == "review_state_changed"));
                }
            }
            assert_eq!(
                github.calls.pull_request_statuses.load(Ordering::Relaxed),
                index + 2
            );
        }
    }

    #[test]
    fn pull_request_service_refreshes_old_snapshots_without_review_keys_once() {
        let temp = tempfile::tempdir().expect("create temp home");
        let environment = RuntimeEnvironment::new(
            temp.path(),
            [("HOME".to_owned(), temp.path().display().to_string())],
        );
        let repository = GitHubRepository {
            owner: "owner".to_owned(),
            name: "repo".to_owned(),
        };
        let mut old = test_pull_request_status(12, "Old snapshot");
        old.review_refresh_key = None;
        let updated_at = "2026-01-01T00:00:00Z";
        PullRequestStore::open(&environment)
            .unwrap()
            .record_pull_request_snapshots_with_updates(
                &repository,
                &[old.clone()],
                &BTreeMap::from([(12, review_timestamp_unix(updated_at).unwrap())]),
            )
            .unwrap();
        let mut fresh = old;
        fresh.review_refresh_key = Some("current-reviews".to_owned());
        let github = CountingGitHub::default();
        *github.update_summaries.lock().unwrap() = vec![PullRequestUpdateSummary {
            number: 12,
            updated_at: updated_at.to_owned(),
            latest_commit_oid: fresh.latest_commit_oid.clone(),
            checks: fresh.checks.clone(),
            review_refresh_key: "current-reviews".to_owned(),
        }];
        *github.statuses.lock().unwrap() = vec![fresh.clone()];
        let service =
            PullRequestService::new(&environment, &github, PullRequestFetchBudget::default());
        let runtime = test_github_runtime();
        for _ in 0..2 {
            let loaded = runtime
                .block_on(service.pull_requests_with_history(&repository, &[12]))
                .unwrap();
            assert_eq!(loaded[0].status, fresh);
        }
        assert_eq!(
            github.calls.pull_request_statuses.load(Ordering::Relaxed),
            1
        );
    }

    #[test]
    fn pull_request_service_refetches_changed_check_summaries() {
        // Verifies: GitHub checks can change without PR updatedAt, so summaries compare check state too.
        let temp = tempfile::tempdir().expect("create temp home");
        let environment = RuntimeEnvironment::new(
            temp.path(),
            [("HOME".to_owned(), temp.path().display().to_string())],
        );
        let github = CountingGitHub::default();
        let repository = GitHubRepository {
            owner: "example-owner".to_owned(),
            name: "api-alpha".to_owned(),
        };
        let pending_check = PullRequestCheck {
            name: "check-description".to_owned(),
            status: PullRequestCheckStatus::Pending,
            required: true,
        };
        let passing_check = PullRequestCheck {
            name: "check-description".to_owned(),
            status: PullRequestCheckStatus::Passing,
            required: true,
        };
        *github
            .update_summaries
            .lock()
            .expect("summary fixture lock") = vec![PullRequestUpdateSummary {
            number: 12,
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
            latest_commit_oid: Some("commit-12".to_owned()),
            checks: vec![pending_check.clone()],
            review_refresh_key: "unchanged-reviews".to_owned(),
        }];
        let mut initial = test_pull_request_status(12, "Pending checks");
        initial.checks = vec![pending_check];
        *github.statuses.lock().expect("status fixture lock") = vec![initial];
        let service =
            PullRequestService::new(&environment, &github, PullRequestFetchBudget::default());
        let runtime = test_github_runtime();
        runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("first PR load fetches details");

        *github
            .update_summaries
            .lock()
            .expect("summary fixture lock") = vec![PullRequestUpdateSummary {
            number: 12,
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
            latest_commit_oid: Some("commit-12".to_owned()),
            checks: vec![passing_check.clone()],
            review_refresh_key: "unchanged-reviews".to_owned(),
        }];
        let mut updated = test_pull_request_status(12, "Passing checks");
        updated.checks = vec![passing_check];
        *github.statuses.lock().expect("status fixture lock") = vec![updated];
        let loaded = runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("changed check summary fetches details");

        assert_eq!(loaded[0].status.title, "Passing checks");
        assert_eq!(
            loaded[0].status.checks[0].status,
            PullRequestCheckStatus::Passing
        );
        assert_eq!(
            github.calls.pull_request_statuses.load(Ordering::Relaxed),
            2
        );
    }

    #[test]
    fn pull_request_service_refetches_stale_snapshot_schema() {
        // Verifies: snapshot-shape changes refresh once even when GitHub updatedAt is unchanged.
        let temp = tempfile::tempdir().expect("create temp home");
        let environment = RuntimeEnvironment::new(
            temp.path(),
            [("HOME".to_owned(), temp.path().display().to_string())],
        );
        let github = CountingGitHub::default();
        let repository = GitHubRepository {
            owner: "example-owner".to_owned(),
            name: "api-alpha".to_owned(),
        };
        *github
            .update_summaries
            .lock()
            .expect("summary fixture lock") = vec![PullRequestUpdateSummary {
            number: 12,
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
            latest_commit_oid: Some("commit-12".to_owned()),
            checks: Vec::new(),
            review_refresh_key: "unchanged-reviews".to_owned(),
        }];
        *github.statuses.lock().expect("status fixture lock") =
            vec![test_pull_request_status(12, "Old schema review")];
        let service =
            PullRequestService::new(&environment, &github, PullRequestFetchBudget::default());
        let runtime = test_github_runtime();
        runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("first PR load fetches details");
        PullRequestStore::open(&environment)
            .expect("store opens")
            .connection()
            .execute("UPDATE pull_request_snapshots SET schema_version = 1", [])
            .expect("snapshot schema is downgraded");

        *github.statuses.lock().expect("status fixture lock") =
            vec![test_pull_request_status(12, "Current schema review")];
        let loaded = runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("stale schema fetches details");

        assert_eq!(loaded[0].status.title, "Current schema review");
        assert_eq!(
            github.calls.pull_request_statuses.load(Ordering::Relaxed),
            2
        );
    }

    #[test]
    fn pull_request_service_fetches_changed_summaries_and_records_new_snapshot() {
        // Verifies: a newer GitHub updatedAt summary triggers a deep refresh and history update.
        let temp = tempfile::tempdir().expect("create temp home");
        let environment = RuntimeEnvironment::new(
            temp.path(),
            [("HOME".to_owned(), temp.path().display().to_string())],
        );
        let github = CountingGitHub::default();
        let repository = GitHubRepository {
            owner: "example-owner".to_owned(),
            name: "api-alpha".to_owned(),
        };
        *github
            .update_summaries
            .lock()
            .expect("summary fixture lock") = vec![PullRequestUpdateSummary {
            number: 12,
            updated_at: "2026-01-01T00:00:00Z".to_owned(),
            latest_commit_oid: Some("commit-12".to_owned()),
            checks: Vec::new(),
            review_refresh_key: "unchanged-reviews".to_owned(),
        }];
        *github.statuses.lock().expect("status fixture lock") =
            vec![test_pull_request_status(12, "Initial review")];
        let service =
            PullRequestService::new(&environment, &github, PullRequestFetchBudget::default());
        let runtime = test_github_runtime();
        runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("first PR load fetches details");

        *github
            .update_summaries
            .lock()
            .expect("summary fixture lock") = vec![PullRequestUpdateSummary {
            number: 12,
            updated_at: "2026-01-02T00:00:00Z".to_owned(),
            latest_commit_oid: Some("commit-12".to_owned()),
            checks: Vec::new(),
            review_refresh_key: "unchanged-reviews".to_owned(),
        }];
        *github.statuses.lock().expect("status fixture lock") =
            vec![test_pull_request_status(12, "Updated review")];
        let loaded = runtime
            .block_on(service.pull_requests_with_history(&repository, &[12]))
            .expect("changed PR load fetches details");

        assert_eq!(loaded[0].status.title, "Updated review");
        assert!(loaded[0]
            .history
            .iter()
            .any(|event| event.kind == "first_seen"));
        assert_eq!(
            github.calls.pull_request_statuses.load(Ordering::Relaxed),
            2
        );
    }

    #[test]
    fn traced_github_client_caches_facts_and_pull_request_lookups() {
        let inner = CountingGitHub::default();
        let calls = Arc::clone(&inner.calls);
        let client = TracedGitHubClient {
            inner,
            perf: PerfLog::disabled(),
            repo: "example-owner/example-repo".to_owned(),
            cache: Arc::new(Mutex::new(GitHubFactCache::default())),
            durable_auth_cache: None,
        };
        let repository = GitHubRepository {
            owner: "example-owner".to_owned(),
            name: "example-repo".to_owned(),
        };
        let head = PullRequestHead::same_repository("example-owner", "topic/root");

        let runtime = test_github_runtime();
        runtime
            .block_on(client.authenticated_user())
            .expect("first user loads");
        runtime
            .block_on(client.authenticated_user())
            .expect("second user is cached");
        runtime
            .block_on(client.repository_access(&repository))
            .expect("first access loads");
        runtime
            .block_on(client.repository_access(&repository))
            .expect("second access is cached");
        runtime
            .block_on(client.find_open_pull_request(&repository, &head))
            .expect("first head lookup loads");
        runtime
            .block_on(client.find_open_pull_request(&repository, &head))
            .expect("second head lookup is cached");
        runtime
            .block_on(client.find_pull_request_by_number(&repository, 7))
            .expect("number lookup reuses head result");
        runtime
            .block_on(client.pull_request_statuses(&repository, &[7]))
            .expect("status lookup is traced");
        runtime
            .block_on(client.update_pull_request(
                &repository,
                7,
                PullRequestUpdate {
                    title: Some("Updated title".to_owned()),
                    body: None,
                    base: None,
                },
            ))
            .expect("mutation refreshes cache");
        let updated = runtime
            .block_on(client.find_open_pull_request(&repository, &head))
            .expect("post-update lookup is cached")
            .expect("cached PR exists");

        assert_eq!(updated.title, "Updated title");
        assert_eq!(calls.authenticated_user.load(Ordering::Relaxed), 1);
        assert_eq!(calls.repository_access.load(Ordering::Relaxed), 1);
        assert_eq!(calls.find_open_pull_request.load(Ordering::Relaxed), 1);
        assert_eq!(calls.find_pull_request_by_number.load(Ordering::Relaxed), 0);
        assert_eq!(calls.pull_request_statuses.load(Ordering::Relaxed), 1);
        assert_eq!(calls.update_pull_request.load(Ordering::Relaxed), 1);
    }

    fn test_github_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime builds")
    }

    fn test_pull_request_status(number: u64, title: &str) -> PullRequestStatusRecord {
        PullRequestStatusRecord {
            number,
            title: title.to_owned(),
            url: Some(format!(
                "https://github.com/example-owner/api-alpha/pull/{number}"
            )),
            created_at: Some("2026-01-01T00:00:00Z".to_owned()),
            head_branch: format!("topic/pr-{number}"),
            base_branch: "main".to_owned(),
            default_branch: Some("main".to_owned()),
            author: Some("example-author".to_owned()),
            assignees: Vec::new(),
            draft: false,
            merged: false,
            closed: false,
            merged_at: None,
            closed_at: None,
            check_status: PullRequestCheckStatus::Passing,
            checks: Vec::new(),
            merge_status: PullRequestMergeStatus::Mergeable,
            review_status: PullRequestReviewStatus::ReviewRequired,
            review_refresh_key: Some("unchanged-reviews".to_owned()),
            auto_merge_status: PullRequestAutoMergeStatus::NotConfigured,
            requested_reviewers: ReviewerSelection::default(),
            suggested_reviewers: Vec::new(),
            approved_reviewers: Vec::new(),
            changes_requested_reviewers: Vec::new(),
            commented_reviewers: Vec::new(),
            addressed_reviewers: Vec::new(),
            reviewer_responses: Vec::new(),
            reviewer_mentions: Vec::new(),
            dismissed_reviewers: Vec::new(),
            review_activity: Vec::new(),
            timeline_events: Vec::new(),
            labels: Vec::new(),
            latest_commit_oid: Some(format!("commit-{number}")),
        }
    }

    fn test_pull_request(
        repository: &GitHubRepository,
        number: u64,
        head_branch: &str,
        base_branch: &str,
    ) -> PullRequestRecord {
        PullRequestRecord {
            number,
            title: "Example PR".to_owned(),
            body: None,
            head_branch: head_branch.to_owned(),
            base_branch: base_branch.to_owned(),
            html_url: Some(format!(
                "https://github.com/{}/{}/pull/{number}",
                repository.owner, repository.name
            )),
            draft: false,
            merged: false,
            reviewers: ReviewerSelection::default(),
        }
    }
}
