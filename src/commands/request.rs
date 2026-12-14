use super::*;

/// Parsed operator intent after clap has validated subcommand-specific flags.
pub(super) enum CommandRequest {
    Default,
    Log,
    Status(StatusRequest),
    PreviousCommit,
    NextCommit,
    Diff(DiffRequest),
    Clone(CloneRequest),
    Work(WorkRequest),
    Stack(StackRequest),
    Shell(ShellRequest),
    Open(OpenRequest),
    Review(ReviewRequest),
    Feedback(feedback::FeedbackRequest),
    Fork(ForkRequest),
    RemoteStatus(RemoteStatusRequest),
    Fetch(FetchRequest),
    Push(PushRequest),
    Sync(SyncRequest),
    Check,
    Change(change::ChangeRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffRequest {
    pub(super) revision: Option<String>,
    pub(super) paths: Vec<String>,
    pub(super) no_tests: bool,
    pub(super) tool: Option<String>,
    pub(super) tool_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StatusRequest {
    pub(super) revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CloneRequest {
    pub(super) repository: String,
    pub(super) destination: Option<PathBuf>,
    pub(super) locate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WorkRequest {
    Add(WorkAddRequest),
    List(WorkListRequest),
    Info(WorkInfoRequest),
    Complete(WorkCompleteRequest),
    Root(WorkRootRequest),
    Trunk(WorkTrunkRequest),
    Delete(WorkDeleteRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StackRequest {
    Show,
    Open { print: bool },
    Refresh,
    Move(StackMoveRequest),
    Plan(StackPlanRequest),
    Publish(StackPublishRequest),
    SetReadiness(StackReadinessRequest),
    Close(StackCloseRequest),
    Dismiss { url: String, hide: bool },
    Dismissed,
    CompleteReviewers(StackReviewerCompleteRequest),
    Status(StackStatusRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackCloseRequest {
    pub(super) revisions: Vec<String>,
    pub(super) expected_url: Option<String>,
    pub(super) dismiss: bool,
    pub(super) yes: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackMoveRequest {
    pub(super) revisions: Vec<String>,
    pub(super) target: StackMoveTarget,
    pub(super) no_sync: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackReviewerCompleteRequest {
    pub(super) prefix: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackStatusRequest {
    pub(super) all: bool,
    pub(super) scope: StackStatusScope,
    pub(super) repo_filters: Vec<String>,
    pub(super) parallelism: usize,
    pub(super) format: StackStatusFormat,
    pub(super) interactive: bool,
    pub(super) refresh_seconds: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StackStatusScope {
    Mine,
    Everyone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StackStatusFormat {
    Human,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackPublishRequest {
    pub(super) revisions: Vec<String>,
    pub(super) task_id: Option<String>,
    pub(super) no_task_id: bool,
    pub(super) labels: Vec<String>,
    pub(super) reviewers: Vec<ReviewerTarget>,
    pub(super) fixes: Vec<String>,
    pub(super) fixes_attached: bool,
    pub(super) ready: Vec<StackPublishReadinessSelector>,
    pub(super) draft: Vec<StackPublishReadinessSelector>,
    pub(super) apply_to_stack: bool,
    pub(super) no_event_handlers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackReadinessRequest {
    pub(super) url: String,
    pub(super) draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StackPublishReadinessSelector {
    All,
    Revisions(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StackPlanRequest {
    pub(super) revisions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkAddRequest {
    pub(super) name: String,
    pub(super) revision: Option<String>,
    pub(super) task_id: Option<String>,
    pub(super) project: Option<String>,
    pub(super) child: bool,
    pub(super) shell_cd_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkListRequest {
    pub(super) all: bool,
    pub(super) prefix: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkInfoRequest {
    pub(super) format: WorkInfoFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkInfoFormat {
    Human,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkCompleteRequest {
    pub(super) prefix: String,
    pub(super) repositories: bool,
    pub(super) workspaces: bool,
    pub(super) navigation: bool,
    pub(super) format: WorkCompleteFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkCompleteFormat {
    Simple,
    Picker,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkRootRequest {
    pub(super) key: String,
    pub(super) navigation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkTrunkRequest {
    pub(super) shell_cd_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkDeleteRequest {
    pub(super) name: Option<String>,
    pub(super) shell_cd_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ShellRequest {
    Init(ShellInitRequest),
    Title,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ShellInitRequest {
    pub(super) shell: ShellKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OpenRequest {
    pub(super) target: OpenTarget,
    pub(super) repository: Option<String>,
    pub(super) repo_filters: Vec<String>,
    pub(super) print: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OpenTarget {
    Repository,
    File { path: PathBuf, line: Option<u64> },
    PullRequest { selector: Option<String> },
    PullRequests { all: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReviewRequest {
    pub(super) action: ReviewAction,
    pub(super) repo_filters: Vec<String>,
    pub(super) interactive: bool,
    pub(super) refresh_seconds: u64,
    pub(super) format: ReviewFormat,
    pub(super) cached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ForkRequest {
    Sync(ForkSyncRequest),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ForkSyncRequest {
    pub(super) branch: Option<String>,
    pub(super) upstream_remote: String,
    pub(super) upstream_url: Option<String>,
    pub(super) fix_remotes: bool,
    pub(super) remote_setup: bool,
    pub(super) push: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ReviewAction {
    Show,
    Dismiss {
        selector: String,
        until: ReviewDismissUntil,
    },
    Dismissed,
    History {
        selector: String,
    },
    Undismiss {
        selector: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum ReviewDismissUntil {
    #[default]
    Attention,
    PeerApproval,
    UserApproval {
        login: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReviewFormat {
    Human,
    Json,
    JsonV2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemoteStatusRequest {
    pub(super) all: bool,
    pub(super) repository: Option<String>,
    pub(super) repo_filters: Vec<String>,
    pub(super) changed: bool,
    pub(super) parallelism: usize,
    pub(super) format: RemoteStatusFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteStatusFormat {
    Human,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FetchRequest {
    pub(super) all: bool,
    pub(super) repository: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SyncRequest {
    pub(super) all: bool,
    pub(super) repo: bool,
    pub(super) stack: bool,
    pub(super) revision: Option<String>,
    pub(super) repo_filters: Vec<String>,
    pub(super) rebase_strategy_override: Option<RepoSyncRebaseStrategy>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PushRequest {
    pub(super) revision: Option<String>,
    pub(super) tracked: bool,
}

impl CommandRequest {
    pub(super) fn from_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        match matches.subcommand() {
            Some(("change", matches)) => {
                Ok(Self::Change(change::ChangeRequest::from_matches(matches)))
            }
            Some(("diff", matches)) => Ok(Self::Diff(DiffRequest {
                revision: revision(matches),
                paths: diff_paths(matches),
                no_tests: matches.get_flag("no-tests"),
                tool: diff_tool(matches)?,
                tool_args: diff_tool_args(matches),
            })),
            Some(("clone", matches)) => Ok(Self::Clone(CloneRequest {
                repository: required_arg(matches, "repository"),
                destination: matches.get_one::<PathBuf>("destination").cloned(),
                locate: matches.get_flag("locate"),
            })),
            Some(("work", matches)) => Ok(Self::Work(work_request(matches)?)),
            Some(("stack" | "sk", matches)) => Ok(Self::Stack(stack_request(matches)?)),
            Some(("shell", matches)) => Ok(Self::Shell(shell_request(matches)?)),
            Some(("open" | "o", matches)) => Ok(Self::Open(open_request(matches)?)),
            Some(("review", matches)) => Ok(Self::Review(review_request(matches)?)),
            Some(("feedback", matches)) => Ok(Self::Feedback(
                feedback::FeedbackRequest::from_matches(matches),
            )),
            Some(("fork", matches)) => Ok(Self::Fork(fork_request(matches)?)),
            Some(("log", _)) => Ok(Self::Log),
            Some(("status" | "st", matches)) => Ok(Self::Status(StatusRequest {
                revision: revision(matches),
            })),
            Some(("prev-commit" | "prev", _)) => Ok(Self::PreviousCommit),
            Some(("next-commit" | "next", _)) => Ok(Self::NextCommit),
            Some(("check", _)) => Ok(Self::Check),
            Some(("remote-status" | "rs", matches)) => {
                Ok(Self::RemoteStatus(remote_status_request(matches)?))
            }
            Some(("fetch" | "f", matches)) => Ok(Self::Fetch(FetchRequest {
                all: matches.get_flag("all"),
                repository: repository_arg(matches),
            })),
            Some(("push", matches)) => Ok(Self::Push(PushRequest {
                revision: revision(matches),
                tracked: matches.get_flag("tracked"),
            })),
            Some(("sync", matches)) => Ok(Self::Sync(sync_request(matches)?)),
            None => Ok(Self::Default),
            _ => unreachable!("clap rejects unknown subcommands"),
        }
    }

    pub(super) fn perf_attrs(&self) -> Vec<PerfAttr> {
        let command_path = self.command_path();
        let mut attrs = vec![
            perf_attr(
                "command",
                command_path
                    .split_once('.')
                    .map_or(command_path, |(command, _)| command),
            ),
            perf_attr("command_path", command_path),
        ];
        if let Some((_, subcommand)) = command_path.split_once('.') {
            attrs.push(perf_attr("subcommand", subcommand));
        }

        match self {
            Self::Default | Self::Log | Self::PreviousCommit | Self::NextCommit | Self::Check => {}
            Self::Status(request) => {
                attrs.extend([perf_attr("has_revision", request.revision.is_some())])
            }
            Self::Diff(request) => attrs.extend([
                perf_attr("has_revision", request.revision.is_some()),
                perf_attr("path_count", request.paths.len()),
                perf_attr("no_tests", request.no_tests),
                perf_attr("has_tool", request.tool.is_some()),
                perf_attr("tool_arg_count", request.tool_args.len()),
            ]),
            Self::Clone(request) => attrs.extend([
                perf_attr("has_destination", request.destination.is_some()),
                perf_attr("locate", request.locate),
            ]),
            Self::Change(_) => {}
            Self::Feedback(request) => {
                attrs.push(perf_attr("has_revision", request.revision.is_some()))
            }
            Self::Work(request) => add_work_perf_attrs(&mut attrs, request),
            Self::Stack(request) => add_stack_perf_attrs(&mut attrs, request),
            Self::Shell(ShellRequest::Init(request)) => {
                attrs.extend([perf_attr("shell", shell_kind_name(request.shell))])
            }
            Self::Shell(ShellRequest::Title) => {}
            Self::Open(request) => add_open_perf_attrs(&mut attrs, request),
            Self::Review(request) => attrs.extend([
                perf_attr("repo_filter_count", request.repo_filters.len()),
                perf_attr("format", review_format_name(request.format)),
                perf_attr("interactive", request.interactive),
                perf_attr("refresh_seconds", request.refresh_seconds),
                perf_attr("cached", request.cached),
            ]),
            Self::Fork(ForkRequest::Sync(request)) => attrs.extend([
                perf_attr("has_branch", request.branch.is_some()),
                perf_attr("has_upstream_url", request.upstream_url.is_some()),
                perf_attr("fix_remotes", request.fix_remotes),
                perf_attr("remote_setup", request.remote_setup),
                perf_attr("push", request.push),
            ]),
            Self::RemoteStatus(request) => attrs.extend([
                perf_attr("all", request.all),
                perf_attr("has_repository", request.repository.is_some()),
                perf_attr("repo_filter_count", request.repo_filters.len()),
                perf_attr("changed", request.changed),
                perf_attr("parallelism", request.parallelism),
                perf_attr("format", remote_status_format_name(request.format)),
            ]),
            Self::Fetch(request) => attrs.extend([
                perf_attr("all", request.all),
                perf_attr("has_repository", request.repository.is_some()),
            ]),
            Self::Push(request) => attrs.extend([
                perf_attr("has_revision", request.revision.is_some()),
                perf_attr("tracked", request.tracked),
            ]),
            Self::Sync(request) => attrs.extend([
                perf_attr("mode", sync_mode(request)),
                perf_attr("all", request.all),
                perf_attr("repo", request.repo),
                perf_attr("stack", request.stack),
                perf_attr("has_revision", request.revision.is_some()),
                perf_attr("repo_filter_count", request.repo_filters.len()),
                perf_attr("force_rebase", request.rebase_strategy_override.is_some()),
            ]),
        }
        attrs
    }

    fn command_path(&self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Change(request) => request.command_path(),
            Self::Feedback(_) => "feedback",
            Self::Log => "log",
            Self::Status(_) => "status",
            Self::PreviousCommit => "prev-commit",
            Self::NextCommit => "next-commit",
            Self::Diff(_) => "diff",
            Self::Clone(_) => "clone",
            Self::Work(WorkRequest::Add(_)) => "work.add",
            Self::Work(WorkRequest::List(_)) => "work.list",
            Self::Work(WorkRequest::Info(_)) => "work.info",
            Self::Work(WorkRequest::Complete(_)) => "work.complete",
            Self::Work(WorkRequest::Root(_)) => "work.root",
            Self::Work(WorkRequest::Trunk(_)) => "work.trunk",
            Self::Work(WorkRequest::Delete(_)) => "work.delete",
            Self::Stack(StackRequest::Show) => "stack.show",
            Self::Stack(StackRequest::Open { .. }) => "stack.open",
            Self::Stack(StackRequest::Refresh) => "stack.refresh",
            Self::Stack(StackRequest::Move(_)) => "stack.move",
            Self::Stack(StackRequest::Plan(_)) => "stack.plan",
            Self::Stack(StackRequest::Publish(_) | StackRequest::SetReadiness(_)) => {
                "stack.publish"
            }
            Self::Stack(StackRequest::CompleteReviewers(_)) => "stack.complete-reviewers",
            Self::Stack(StackRequest::Status(_)) => "stack.status",
            Self::Stack(StackRequest::Close(_)) => "stack.close",
            Self::Stack(StackRequest::Dismiss { hide: true, .. }) => "stack.dismiss",
            Self::Stack(StackRequest::Dismiss { hide: false, .. }) => "stack.undismiss",
            Self::Stack(StackRequest::Dismissed) => "stack.dismissed",
            Self::Shell(ShellRequest::Init(_)) => "shell.init",
            Self::Shell(ShellRequest::Title) => "shell.title",
            Self::Open(OpenRequest {
                target: OpenTarget::Repository,
                ..
            }) => "open.repository",
            Self::Open(OpenRequest {
                target: OpenTarget::File { .. },
                ..
            }) => "open.file",
            Self::Open(OpenRequest {
                target: OpenTarget::PullRequest { .. },
                ..
            }) => "open.pr",
            Self::Open(OpenRequest {
                target: OpenTarget::PullRequests { .. },
                ..
            }) => "open.prs",
            Self::Review(_) => "review",
            Self::Fork(ForkRequest::Sync(_)) => "fork.sync",
            Self::RemoteStatus(_) => "remote-status",
            Self::Fetch(_) => "fetch",
            Self::Push(_) => "push",
            Self::Sync(_) => "sync",
            Self::Check => "check",
        }
    }
}

fn add_work_perf_attrs(attrs: &mut Vec<PerfAttr>, request: &WorkRequest) {
    match request {
        WorkRequest::Add(request) => attrs.extend([
            perf_attr("has_revision", request.revision.is_some()),
            perf_attr("has_task_id", request.task_id.is_some()),
            perf_attr("has_project", request.project.is_some()),
            perf_attr("child", request.child),
            perf_attr("shell_cd_target", request.shell_cd_target),
        ]),
        WorkRequest::List(request) => attrs.extend([
            perf_attr("all", request.all),
            perf_attr("has_prefix", !request.prefix.is_empty()),
        ]),
        WorkRequest::Info(request) => {
            attrs.extend([perf_attr("format", work_info_format_name(request.format))])
        }
        WorkRequest::Complete(request) => attrs.extend([
            perf_attr("has_prefix", !request.prefix.is_empty()),
            perf_attr("repositories", request.repositories),
            perf_attr("workspaces", request.workspaces),
            perf_attr("navigation", request.navigation),
            perf_attr("format", work_complete_format_name(request.format)),
        ]),
        WorkRequest::Root(request) => attrs.extend([perf_attr("navigation", request.navigation)]),
        WorkRequest::Trunk(request) => {
            attrs.extend([perf_attr("shell_cd_target", request.shell_cd_target)])
        }
        WorkRequest::Delete(request) => attrs.extend([
            perf_attr("has_name", request.name.is_some()),
            perf_attr("shell_cd_target", request.shell_cd_target),
        ]),
    }
}

fn add_stack_perf_attrs(attrs: &mut Vec<PerfAttr>, request: &StackRequest) {
    match request {
        StackRequest::Show
        | StackRequest::Refresh
        | StackRequest::Dismiss { .. }
        | StackRequest::Dismissed => {}
        StackRequest::Close(request) => attrs.extend([
            perf_attr("revision_count", request.revisions.len()),
            perf_attr("dismiss", request.dismiss),
        ]),
        StackRequest::Open { print } => attrs.extend([perf_attr("print", *print)]),
        StackRequest::Move(request) => attrs.extend([
            perf_attr("target", stack_move_target_name(&request.target)),
            perf_attr("revision_count", request.revisions.len()),
            perf_attr("explicit_revisions", !request.revisions.is_empty()),
            perf_attr("no_sync", request.no_sync),
        ]),
        StackRequest::Plan(request) => attrs.extend([
            perf_attr("revision_count", request.revisions.len()),
            perf_attr("explicit_revisions", !request.revisions.is_empty()),
        ]),
        StackRequest::Publish(request) => attrs.extend([
            perf_attr("revision_count", request.revisions.len()),
            perf_attr("explicit_revisions", !request.revisions.is_empty()),
            perf_attr("has_task_id", request.task_id.is_some()),
            perf_attr("no_task_id", request.no_task_id),
            perf_attr("label_count", request.labels.len()),
            perf_attr("reviewer_arg_count", request.reviewers.len()),
            perf_attr("fixes_count", request.fixes.len()),
            perf_attr("fixes_attached", request.fixes_attached),
            perf_attr("ready_selector_count", request.ready.len()),
            perf_attr("draft_selector_count", request.draft.len()),
            perf_attr("apply_to_stack", request.apply_to_stack),
            perf_attr("event_handlers", !request.no_event_handlers),
        ]),
        StackRequest::SetReadiness(request) => attrs.extend([
            perf_attr("readiness_only", true),
            perf_attr("draft", request.draft),
        ]),
        StackRequest::CompleteReviewers(request) => {
            attrs.extend([perf_attr("has_prefix", !request.prefix.is_empty())])
        }
        StackRequest::Status(request) => attrs.extend([
            perf_attr("all", request.all),
            perf_attr("everyone", request.scope == StackStatusScope::Everyone),
            perf_attr("repo_filter_count", request.repo_filters.len()),
            perf_attr("parallelism", request.parallelism),
            perf_attr("format", stack_status_format_name(request.format)),
            perf_attr("interactive", request.interactive),
            perf_attr("refresh_seconds", request.refresh_seconds),
        ]),
    }
}

fn work_complete_format_name(format: WorkCompleteFormat) -> &'static str {
    match format {
        WorkCompleteFormat::Simple => "simple",
        WorkCompleteFormat::Picker => "picker",
    }
}

fn stack_status_format_name(format: StackStatusFormat) -> &'static str {
    match format {
        StackStatusFormat::Human => "human",
        StackStatusFormat::Json => "json",
    }
}

fn work_info_format_name(format: WorkInfoFormat) -> &'static str {
    match format {
        WorkInfoFormat::Human => "human",
        WorkInfoFormat::Json => "json",
    }
}

fn add_open_perf_attrs(attrs: &mut Vec<PerfAttr>, request: &OpenRequest) {
    attrs.extend([
        perf_attr("has_repository", request.repository.is_some()),
        perf_attr("repo_filter_count", request.repo_filters.len()),
        perf_attr("print", request.print),
    ]);
    match &request.target {
        OpenTarget::Repository => {}
        OpenTarget::File { line, .. } => {
            attrs.extend([perf_attr("has_line", line.is_some())]);
        }
        OpenTarget::PullRequest { selector } => {
            attrs.extend([perf_attr("has_selector", selector.is_some())]);
        }
        OpenTarget::PullRequests { all } => {
            attrs.extend([perf_attr("all", *all)]);
        }
    }
}

fn stack_move_target_name(target: &StackMoveTarget) -> &'static str {
    match target {
        StackMoveTarget::Onto(_) => "onto",
        StackMoveTarget::Trunk => "trunk",
    }
}

fn shell_kind_name(shell: ShellKind) -> &'static str {
    match shell {
        ShellKind::Bash => "bash",
    }
}

pub(super) fn review_format_name(format: ReviewFormat) -> &'static str {
    match format {
        ReviewFormat::Human => "human",
        ReviewFormat::Json => "json",
        ReviewFormat::JsonV2 => "json-v2",
    }
}

fn remote_status_format_name(format: RemoteStatusFormat) -> &'static str {
    match format {
        RemoteStatusFormat::Human => "human",
        RemoteStatusFormat::Json => "json",
    }
}

fn sync_mode(request: &SyncRequest) -> &'static str {
    if request.all {
        "all"
    } else if request.repo {
        "repo"
    } else if request.stack {
        "stack"
    } else if request.revision.is_some() {
        "revision"
    } else {
        "tracked"
    }
}

fn required_arg(matches: &ArgMatches, name: &str) -> String {
    matches
        .get_one::<String>(name)
        .cloned()
        .expect("clap enforces required arguments")
}

fn string_arg(matches: &ArgMatches, name: &str) -> Option<String> {
    matches.get_one::<String>(name).cloned()
}

/// Parses work subcommands, defaulting to the local workspace list.
fn work_request(matches: &ArgMatches) -> Result<WorkRequest, clap::Error> {
    match matches.subcommand() {
        None => Ok(WorkRequest::List(WorkListRequest {
            all: false,
            prefix: String::new(),
        })),
        Some(("add", matches)) => Ok(WorkRequest::Add(WorkAddRequest {
            name: required_arg(matches, "name"),
            revision: revision(matches),
            task_id: task_id(matches),
            project: project(matches),
            child: matches.get_flag("child"),
            shell_cd_target: matches.get_flag("shell-cd-target"),
        })),
        Some(("list", matches)) => Ok(WorkRequest::List(WorkListRequest {
            all: matches.get_flag("all"),
            prefix: string_arg(matches, "prefix").unwrap_or_default(),
        })),
        Some(("info", matches)) => Ok(WorkRequest::Info(WorkInfoRequest {
            format: work_info_format(matches),
        })),
        Some(("complete", matches)) => Ok(WorkRequest::Complete(WorkCompleteRequest {
            prefix: string_arg(matches, "prefix").unwrap_or_default(),
            repositories: matches.get_flag("repositories"),
            workspaces: matches.get_flag("workspaces"),
            navigation: matches.get_flag("navigation"),
            format: work_complete_format(matches),
        })),
        Some(("root", matches)) => Ok(WorkRequest::Root(WorkRootRequest {
            key: required_arg(matches, "key"),
            navigation: matches.get_flag("navigation"),
        })),
        Some(("trunk", matches)) => Ok(WorkRequest::Trunk(WorkTrunkRequest {
            shell_cd_target: matches.get_flag("shell-cd-target"),
        })),
        Some(("delete", matches)) => Ok(WorkRequest::Delete(WorkDeleteRequest {
            name: string_arg(matches, "name"),
            shell_cd_target: matches.get_flag("shell-cd-target"),
        })),
        _ => Err(clap::Error::raw(
            ErrorKind::MissingSubcommand,
            "`jx work` requires `add`, `list`, `complete`, `root`, `trunk`, or `delete`",
        )),
    }
}

fn stack_request(matches: &ArgMatches) -> Result<StackRequest, clap::Error> {
    if matches.get_flag("interactive") {
        return Ok(StackRequest::Open {
            print: matches.get_flag("print"),
        });
    }

    let move_revisions = revisions(matches);
    if let Some(target) = matches.get_one::<String>("onto") {
        return Ok(StackRequest::Move(StackMoveRequest {
            revisions: move_revisions,
            target: StackMoveTarget::Onto(target.clone()),
            no_sync: matches.get_flag("no-sync"),
        }));
    }
    if matches.get_flag("trunk") || !move_revisions.is_empty() {
        return Ok(StackRequest::Move(StackMoveRequest {
            revisions: move_revisions,
            target: StackMoveTarget::Trunk,
            no_sync: matches.get_flag("no-sync"),
        }));
    }

    match matches.subcommand() {
        Some(("show", _)) => Ok(StackRequest::Show),
        Some(("open", matches)) => Ok(StackRequest::Open {
            print: matches.get_flag("print"),
        }),
        Some(("refresh", _)) => Ok(StackRequest::Refresh),
        Some(("plan", matches)) => Ok(StackRequest::Plan(stack_plan_request(matches))),
        Some(("publish", matches)) => stack_publish_command(matches),
        Some(("close", matches)) => Ok(StackRequest::Close(StackCloseRequest {
            revisions: revisions(matches),
            expected_url: string_arg(matches, "expect-request"),
            dismiss: matches.get_flag("dismiss"),
            yes: matches.get_flag("yes"),
        })),
        Some((name @ ("dismiss" | "undismiss"), matches)) => Ok(StackRequest::Dismiss {
            url: required_arg(matches, "url"),
            hide: name == "dismiss",
        }),
        Some(("dismissed", _)) => Ok(StackRequest::Dismissed),
        Some(("complete-reviewers", matches)) => Ok(StackRequest::CompleteReviewers(
            stack_reviewer_complete_request(matches),
        )),
        Some(("status", matches)) => Ok(StackRequest::Status(stack_status_request(matches)?)),
        _ => Ok(StackRequest::Show),
    }
}

fn stack_publish_command(matches: &ArgMatches) -> Result<StackRequest, clap::Error> {
    let request = stack_publish_request(matches)?;
    let Some(url) = string_arg(matches, "readiness-only") else {
        return Ok(StackRequest::Publish(request));
    };
    let draft = match (request.ready.as_slice(), request.draft.as_slice()) {
        ([StackPublishReadinessSelector::All], []) => false,
        ([], [StackPublishReadinessSelector::All]) => true,
        _ => {
            return Err(clap::Error::raw(
                ErrorKind::InvalidValue,
                "--readiness-only requires exactly one of --ready or --draft without a revset",
            ))
        }
    };
    Ok(StackRequest::SetReadiness(StackReadinessRequest {
        url,
        draft,
    }))
}

fn stack_publish_request(matches: &ArgMatches) -> Result<StackPublishRequest, clap::Error> {
    Ok(StackPublishRequest {
        revisions: revisions(matches),
        task_id: task_id(matches),
        no_task_id: matches.get_flag("no-task-id"),
        labels: labels(matches),
        reviewers: reviewers(matches)?,
        fixes: fixes(matches),
        fixes_attached: fixes_attached(matches),
        ready: readiness_selectors(matches, "ready"),
        draft: readiness_selectors(matches, "draft"),
        apply_to_stack: matches.get_flag("apply-to-stack"),
        no_event_handlers: matches.get_flag("no-event-handlers"),
    })
}

fn stack_reviewer_complete_request(matches: &ArgMatches) -> StackReviewerCompleteRequest {
    StackReviewerCompleteRequest {
        prefix: string_arg(matches, "prefix").unwrap_or_default(),
    }
}

fn stack_status_request(matches: &ArgMatches) -> Result<StackStatusRequest, clap::Error> {
    let format = stack_status_format(matches);
    let interactive = matches.get_flag("interactive");
    if interactive && format == StackStatusFormat::Json {
        return Err(clap::Error::raw(
            ErrorKind::ArgumentConflict,
            "stack status --interactive cannot be used with --format json",
        ));
    }
    Ok(StackStatusRequest {
        all: matches.get_flag("all"),
        scope: if matches.get_flag("everyone") {
            StackStatusScope::Everyone
        } else {
            StackStatusScope::Mine
        },
        repo_filters: stack_status_repo_filters(matches),
        parallelism: stack_status_parallelism(matches)?,
        format,
        interactive,
        refresh_seconds: dashboard_refresh_seconds(matches)?,
    })
}

fn fork_request(matches: &ArgMatches) -> Result<ForkRequest, clap::Error> {
    match matches.subcommand() {
        Some(("sync", matches)) => Ok(ForkRequest::Sync(ForkSyncRequest {
            branch: string_arg(matches, "branch"),
            upstream_remote: string_arg(matches, "upstream")
                .unwrap_or_else(|| "upstream".to_owned()),
            upstream_url: string_arg(matches, "upstream-url"),
            fix_remotes: matches.get_flag("fix-remotes"),
            remote_setup: !matches.get_flag("no-remote-setup"),
            push: !matches.get_flag("no-push"),
        })),
        _ => unreachable!("clap rejects unknown fork subcommands"),
    }
}

fn review_request(matches: &ArgMatches) -> Result<ReviewRequest, clap::Error> {
    let action = match matches.subcommand() {
        Some(("dismiss", matches)) => ReviewAction::Dismiss {
            selector: required_arg(matches, "pull-request"),
            until: review_dismiss_until(matches)?,
        },
        Some(("dismissed", _)) => ReviewAction::Dismissed,
        Some(("history", matches)) => ReviewAction::History {
            selector: required_arg(matches, "pull-request"),
        },
        Some(("undismiss", matches)) => ReviewAction::Undismiss {
            selector: required_arg(matches, "pull-request"),
        },
        _ => ReviewAction::Show,
    };
    let format = review_format(matches);
    let interactive = matches.get_flag("interactive");
    let cached = matches.get_flag("cached");
    if interactive && format != ReviewFormat::Human {
        return Err(clap::Error::raw(
            ErrorKind::ArgumentConflict,
            "jx review --interactive cannot be used with --format json",
        ));
    }
    if interactive && action != ReviewAction::Show {
        return Err(clap::Error::raw(
            ErrorKind::ArgumentConflict,
            "jx review --interactive cannot be used with review subcommands",
        ));
    }
    if cached && interactive {
        return Err(clap::Error::raw(
            ErrorKind::ArgumentConflict,
            "jx review --cached cannot be used with --interactive",
        ));
    }
    if cached
        && !matches!(
            action,
            ReviewAction::Show | ReviewAction::Dismiss { .. } | ReviewAction::Dismissed
        )
    {
        return Err(clap::Error::raw(
            ErrorKind::ArgumentConflict,
            "jx review --cached supports only inbox display, dismiss, and dismissed",
        ));
    }
    Ok(ReviewRequest {
        action,
        repo_filters: review_repo_filters(matches),
        interactive,
        refresh_seconds: dashboard_refresh_seconds(matches)?,
        format,
        cached,
    })
}

fn stack_status_repo_filters(matches: &ArgMatches) -> Vec<String> {
    repo_filter_values(matches, "repository-filter")
}

fn review_repo_filters(matches: &ArgMatches) -> Vec<String> {
    repo_filter_values(matches, "repository-filter")
}

fn repo_filter_values(matches: &ArgMatches, name: &str) -> Vec<String> {
    matches
        .get_many::<String>(name)
        .into_iter()
        .flatten()
        .map(|filter| filter.trim())
        .filter(|filter| !filter.is_empty())
        .map(str::to_owned)
        .collect()
}

fn readiness_selectors(matches: &ArgMatches, name: &str) -> Vec<StackPublishReadinessSelector> {
    matches
        .get_many::<String>(name)
        .into_iter()
        .flatten()
        .map(|value| {
            if value.is_empty() {
                StackPublishReadinessSelector::All
            } else {
                StackPublishReadinessSelector::Revisions(value.clone())
            }
        })
        .collect()
}

fn stack_plan_request(matches: &ArgMatches) -> StackPlanRequest {
    StackPlanRequest {
        revisions: revisions(matches),
    }
}

fn shell_request(matches: &ArgMatches) -> Result<ShellRequest, clap::Error> {
    match matches.subcommand() {
        Some(("init", matches)) => Ok(ShellRequest::Init(ShellInitRequest {
            shell: shell_kind(matches)?,
        })),
        Some(("title", _)) => Ok(ShellRequest::Title),
        _ => Err(clap::Error::raw(
            ErrorKind::MissingSubcommand,
            "`jx shell` requires `init`",
        )),
    }
}

fn open_request(matches: &ArgMatches) -> Result<OpenRequest, clap::Error> {
    match matches.subcommand() {
        Some(("file", matches)) => Ok(OpenRequest {
            target: open_file_target(matches)?,
            repository: None,
            repo_filters: Vec::new(),
            print: matches.get_flag("print"),
        }),
        Some(("pr", matches)) => Ok(OpenRequest {
            target: OpenTarget::PullRequest {
                selector: open_pr_selector(matches),
            },
            repository: None,
            repo_filters: Vec::new(),
            print: matches.get_flag("print"),
        }),
        Some(("prs", matches)) => Ok(OpenRequest {
            target: OpenTarget::PullRequests {
                all: matches.get_flag("all"),
            },
            repository: repository_arg(matches),
            repo_filters: repo_filters(matches),
            print: matches.get_flag("print"),
        }),
        _ => Ok(OpenRequest {
            target: OpenTarget::Repository,
            repository: repository_arg(matches),
            repo_filters: repo_filters(matches),
            print: matches.get_flag("print"),
        }),
    }
}

fn shell_kind(matches: &ArgMatches) -> Result<ShellKind, clap::Error> {
    match required_arg(matches, "shell").as_str() {
        "bash" => Ok(ShellKind::Bash),
        shell => Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            format!("unsupported shell `{shell}`; supported shells: bash"),
        )),
    }
}

fn task_id(matches: &ArgMatches) -> Option<String> {
    matches.get_one::<String>("task-id").cloned()
}

fn project(matches: &ArgMatches) -> Option<String> {
    matches.get_one::<String>("project").cloned()
}

fn revisions(matches: &ArgMatches) -> Vec<String> {
    matches
        .get_many::<String>("revision")
        .into_iter()
        .flatten()
        .map(|revision| revision.trim())
        .filter(|revision| !revision.is_empty())
        .map(str::to_owned)
        .collect()
}

fn open_file_target(matches: &ArgMatches) -> Result<OpenTarget, clap::Error> {
    let (path, suffix_line) = split_open_file_path_line(&required_arg(matches, "path"))?;
    let positional_line = matches.get_one::<u64>("line").copied();
    if suffix_line.is_some() && positional_line.is_some() {
        return Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            "provide the file line either as PATH:LINE or as a separate LINE, not both",
        ));
    }

    Ok(OpenTarget::File {
        path: PathBuf::from(path),
        line: positional_line.or(suffix_line),
    })
}

fn split_open_file_path_line(path: &str) -> Result<(String, Option<u64>), clap::Error> {
    let Some((file_path, line)) = path.rsplit_once(':') else {
        return Ok((path.to_owned(), None));
    };
    if file_path.is_empty() || line.is_empty() || !line.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok((path.to_owned(), None));
    }

    let line = line.parse::<u64>().map_err(|_| {
        clap::Error::raw(
            ErrorKind::ValueValidation,
            "file line number is too large to open in GitHub",
        )
    })?;
    if line == 0 {
        return Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            "file line number must be greater than zero",
        ));
    }

    Ok((file_path.to_owned(), Some(line)))
}

fn open_pr_selector(matches: &ArgMatches) -> Option<String> {
    matches
        .get_one::<String>("selector")
        .or_else(|| matches.get_one::<String>("commit"))
        .cloned()
}

fn remote_status_request(matches: &ArgMatches) -> Result<RemoteStatusRequest, clap::Error> {
    let all = matches.get_flag("all");
    let targets = remote_status_targets(matches);
    let repository = if all {
        None
    } else {
        if targets.len() > 1 {
            return Err(clap::Error::raw(
                ErrorKind::ValueValidation,
                "jx remote-status accepts only one repository unless --all is set",
            ));
        }
        targets.first().cloned()
    };
    let mut repo_filters = repo_filters(matches);
    if all {
        repo_filters.extend(targets);
    }

    Ok(RemoteStatusRequest {
        all,
        repository,
        repo_filters,
        changed: matches.get_flag("changed"),
        parallelism: remote_status_parallelism(matches)?,
        format: remote_status_format(matches),
    })
}

fn sync_request(matches: &ArgMatches) -> Result<SyncRequest, clap::Error> {
    let all = matches.get_flag("all");
    let targets = sync_targets(matches);
    let revision = if all {
        None
    } else {
        if targets.len() > 1 {
            return Err(clap::Error::raw(
                ErrorKind::ValueValidation,
                "jx sync accepts only one revision unless --all is set",
            ));
        }
        targets.first().cloned()
    };
    let repo_filters = if all { targets } else { Vec::new() };

    Ok(SyncRequest {
        all,
        repo: matches.get_flag("repo"),
        stack: matches.get_flag("stack"),
        revision,
        repo_filters,
        rebase_strategy_override: matches
            .get_flag("rebase")
            .then_some(RepoSyncRebaseStrategy::Always),
    })
}

fn remote_status_targets(matches: &ArgMatches) -> Vec<String> {
    repo_filter_values(matches, "target")
}

fn sync_targets(matches: &ArgMatches) -> Vec<String> {
    repo_filter_values(matches, "target")
}

fn repository_arg(matches: &ArgMatches) -> Option<String> {
    matches.get_one::<String>("repository").cloned()
}

fn repo_filters(matches: &ArgMatches) -> Vec<String> {
    matches
        .get_many::<String>("repo")
        .into_iter()
        .flatten()
        .map(|filter| filter.trim())
        .filter(|filter| !filter.is_empty())
        .map(str::to_owned)
        .collect()
}

fn remote_status_parallelism(matches: &ArgMatches) -> Result<usize, clap::Error> {
    let parallelism = *matches
        .get_one::<usize>("jobs")
        .expect("clap applies the remote-status jobs default");
    if parallelism == 0 {
        return Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            "remote-status jobs must be at least 1",
        ));
    }

    Ok(parallelism)
}

fn remote_status_format(matches: &ArgMatches) -> RemoteStatusFormat {
    match matches
        .get_one::<String>("format")
        .map(String::as_str)
        .expect("clap applies the remote-status format default")
    {
        "human" => RemoteStatusFormat::Human,
        "json" => RemoteStatusFormat::Json,
        _ => unreachable!("clap rejects unsupported remote-status formats"),
    }
}

fn work_info_format(matches: &ArgMatches) -> WorkInfoFormat {
    match matches
        .get_one::<String>("format")
        .map(String::as_str)
        .expect("clap applies the work-info format default")
    {
        "human" => WorkInfoFormat::Human,
        "json" => WorkInfoFormat::Json,
        _ => unreachable!("clap rejects unsupported work-info formats"),
    }
}

fn work_complete_format(matches: &ArgMatches) -> WorkCompleteFormat {
    match matches
        .get_one::<String>("format")
        .map(String::as_str)
        .expect("clap applies the work-complete format default")
    {
        "simple" => WorkCompleteFormat::Simple,
        "picker" => WorkCompleteFormat::Picker,
        _ => unreachable!("clap rejects unsupported work-complete formats"),
    }
}

fn stack_status_parallelism(matches: &ArgMatches) -> Result<usize, clap::Error> {
    let parallelism = *matches
        .get_one::<usize>("jobs")
        .expect("clap applies the stack-status jobs default");
    if parallelism == 0 {
        return Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            "stack status jobs must be at least 1",
        ));
    }

    Ok(parallelism)
}

fn stack_status_format(matches: &ArgMatches) -> StackStatusFormat {
    match matches
        .get_one::<String>("format")
        .map(String::as_str)
        .expect("clap applies the stack-status format default")
    {
        "human" => StackStatusFormat::Human,
        "json" => StackStatusFormat::Json,
        _ => unreachable!("clap rejects unsupported stack-status formats"),
    }
}

fn review_format(matches: &ArgMatches) -> ReviewFormat {
    match matches
        .get_one::<String>("format")
        .map(String::as_str)
        .expect("clap applies the review format default")
    {
        "human" => ReviewFormat::Human,
        "json" => ReviewFormat::Json,
        "json-v2" => ReviewFormat::JsonV2,
        _ => unreachable!("clap rejects unsupported review formats"),
    }
}

fn review_dismiss_until(matches: &ArgMatches) -> Result<ReviewDismissUntil, clap::Error> {
    let Some(until) = matches.get_one::<String>("until") else {
        return Ok(ReviewDismissUntil::Attention);
    };
    let until = until.trim();
    if until == "peer-approval" {
        return Ok(ReviewDismissUntil::PeerApproval);
    }
    if let Some(login) = until.strip_prefix("approval:") {
        let login = login.trim();
        if login.is_empty() {
            return Err(clap::Error::raw(
                ErrorKind::InvalidValue,
                "review dismissal approval target cannot be empty",
            ));
        }
        return Ok(ReviewDismissUntil::UserApproval {
            login: login.to_owned(),
        });
    }

    Err(clap::Error::raw(
        ErrorKind::InvalidValue,
        format!(
            "unsupported review dismissal condition `{until}`; expected `peer-approval` or `approval:USER`"
        ),
    ))
}

fn revision(matches: &ArgMatches) -> Option<String> {
    matches.get_one::<String>("revision").cloned()
}

fn diff_tool(matches: &ArgMatches) -> Result<Option<String>, clap::Error> {
    matches
        .get_one::<String>("tool")
        .map(|tool| {
            let tool = tool.trim();
            if tool.is_empty() {
                Err(clap::Error::raw(
                    ErrorKind::ValueValidation,
                    "`--tool` must not be empty",
                ))
            } else {
                Ok(tool.to_owned())
            }
        })
        .transpose()
}

fn diff_paths(matches: &ArgMatches) -> Vec<String> {
    matches
        .get_many::<String>("path")
        .into_iter()
        .flatten()
        .cloned()
        .collect()
}

fn diff_tool_args(matches: &ArgMatches) -> Vec<String> {
    matches
        .get_many::<String>("tool-args")
        .into_iter()
        .flatten()
        .cloned()
        .collect()
}

pub(super) fn diff_options(
    config: &WorkflowConfig,
    request: DiffRequest,
) -> Result<DiffOptions, clap::Error> {
    let selected_tool = request.tool.or_else(|| config.diff.default_tool.clone());
    let Some(tool_name) = selected_tool else {
        if request.tool_args.is_empty() {
            return Ok(DiffOptions {
                revision: request.revision,
                paths: request.paths,
                no_tests: request.no_tests,
                tool: DiffToolInvocation::Plain,
            });
        }

        return Err(clap::Error::raw(
            ErrorKind::UnknownArgument,
            "trailing diff tool arguments require a configured `diff.default_tool` or `--tool`",
        ));
    };

    let Some(tool) = config.diff.tools.get(&tool_name) else {
        return Err(clap::Error::raw(
            ErrorKind::ValueValidation,
            unknown_diff_tool_message(&tool_name, config.diff.tools.keys()),
        ));
    };

    Ok(DiffOptions {
        revision: request.revision,
        paths: request.paths,
        no_tests: request.no_tests,
        tool: diff_tool_invocation(tool, request.tool_args),
    })
}

fn diff_tool_invocation(tool: &DiffToolConfig, extra_args: Vec<String>) -> DiffToolInvocation {
    match tool {
        DiffToolConfig::External(tool) => {
            let mut args = tool.args.clone();
            args.extend(extra_args);
            DiffToolInvocation::External(ExternalDiffTool {
                command: tool.command.clone(),
                args,
            })
        }
        DiffToolConfig::Pipe(tool) => {
            let mut args = tool.args.clone();
            args.extend(extra_args);
            DiffToolInvocation::Pipe(PipeDiffTool {
                producer_args: tool.producer_args.clone(),
                command: tool.command.clone(),
                args,
            })
        }
    }
}

fn unknown_diff_tool_message<'a>(
    tool_name: &str,
    configured_tools: impl Iterator<Item = &'a String>,
) -> String {
    let configured_tools = configured_tools.cloned().collect::<Vec<_>>();
    if configured_tools.is_empty() {
        format!("diff tool `{tool_name}` is not configured")
    } else {
        format!(
            "diff tool `{tool_name}` is not configured; configured tools: {}",
            configured_tools.join(", ")
        )
    }
}

fn labels(matches: &ArgMatches) -> Vec<String> {
    let mut labels = Vec::new();
    for label in matches
        .get_many::<String>("label")
        .into_iter()
        .flatten()
        .map(|label| label.trim())
        .filter(|label| !label.is_empty())
    {
        if !labels.iter().any(|existing| existing == label) {
            labels.push(label.to_owned());
        }
    }
    labels
}

fn reviewers(matches: &ArgMatches) -> Result<Vec<ReviewerTarget>, clap::Error> {
    matches
        .get_many::<String>("reviewer")
        .into_iter()
        .flatten()
        .map(|reviewer| {
            ReviewerTarget::parse(reviewer).ok_or_else(|| {
                clap::Error::raw(
                    ErrorKind::ValueValidation,
                    format!(
                        "`{reviewer}` is not a valid reviewer name; use a GitHub login or `org/team`"
                    ),
                )
            })
        })
        .collect()
}

fn fixes(matches: &ArgMatches) -> Vec<String> {
    let mut fixes = Vec::new();
    for work_id in matches
        .get_many::<String>("fixes")
        .into_iter()
        .flatten()
        .map(|work_id| work_id.trim())
        .filter(|work_id| !work_id.is_empty())
    {
        if !fixes.iter().any(|existing| existing == work_id) {
            fixes.push(work_id.to_owned());
        }
    }
    fixes
}

fn fixes_attached(matches: &ArgMatches) -> bool {
    matches
        .get_many::<String>("fixes")
        .into_iter()
        .flatten()
        .any(|work_id| work_id.trim().is_empty())
}

pub(super) fn cli() -> ClapCommand {
    ClapCommand::new("jx")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Small, opinionated extensions for everyday jj workflows")
        .arg_required_else_help(false)
        .subcommand_required(false)
        .arg(yes_arg())
        .subcommand(change::change_command())
        .subcommand(feedback::feedback_command())
        .subcommand(
            ClapCommand::new("diff")
                .about("Show a jj diff")
                .arg(diff_revision_arg())
                .arg(no_tests_arg())
                .arg(diff_tool_arg())
                .arg(diff_path_arg())
                .arg(diff_tool_args_arg()),
        )
        .subcommand(ClapCommand::new("log").about("Show the jj log with jx annotations"))
        .subcommand(
            ClapCommand::new("status")
                .visible_alias("st")
                .about("Show jj commit status with description")
                .long_about(
                    "Show jj commit status with description.\n\nWithout -r/--revision, jx shows the working-copy status from jj, including untracked paths. With -r/--revision, jx shows the selected commit's description and changed files without moving the working copy.",
                )
                .arg(status_revision_arg()),
        )
        .subcommand(
            ClapCommand::new("clone")
                .about("Clone or locate a repository in the configured jx layout")
                .long_about(
                    "Clone or locate a repository in the configured jx layout. An owner/repo shorthand uses the matching layout source, or the default source if no rule matches. Use source:owner/repo if multiple sources match.",
                )
                .arg(clone_locate_arg())
                .arg(clone_repository_arg())
                .arg(clone_destination_arg()),
        )
        .subcommand(
            ClapCommand::new("work")
                .about("Manage layout workspaces")
                .long_about(
                    "Manage layout workspaces.\n\nWithout a subcommand, list jj workspaces and roots (same as `jx work list`).",
                )
                .subcommand(
                    ClapCommand::new("add")
                        .about("Add a workspace under the configured hidden layout")
                        .arg(workspace_name_arg())
                        .arg(workspace_revision_arg())
                        .arg(task_id_arg())
                        .arg(project_arg())
                        .arg(work_child_arg())
                        .arg(work_shell_cd_target_arg()),
                )
                .subcommand(
                    ClapCommand::new("list")
                        .about("List jj workspaces and roots")
                        .arg(work_all_arg())
                        .arg(work_prefix_arg()),
                )
                .subcommand(
                    ClapCommand::new("info")
                        .about("Show current workspace metadata and repository identity")
                        .arg(work_info_format_arg()),
                )
                .subcommand(
                    ClapCommand::new("complete")
                        .about("List global work-location completion keys")
                        .arg(work_prefix_arg())
                        .arg(work_repositories_arg())
                        .arg(workspaces_arg())
                        .arg(work_navigation_arg().conflicts_with_all(["repositories", "workspaces"]))
                        .arg(work_complete_format_arg()),
                )
                .subcommand(
                    ClapCommand::new("root")
                        .about("Resolve a global work-location key to its root path")
                        .arg(work_key_arg())
                        .arg(work_navigation_arg()),
                )
                .subcommand(
                    ClapCommand::new("trunk")
                        .about("Print or enter the trunk checkout for the current workspace")
                        .arg(work_shell_cd_target_arg()),
                )
                .subcommand(
                    ClapCommand::new("delete")
                        .about("Delete a managed workspace")
                        .arg(workspace_name_arg().required(false))
                        .arg(work_shell_cd_target_arg()),
                ),
        )
        .subcommand(stack_command())
        .subcommand(fork_command())
        .subcommand(
            ClapCommand::new("shell")
                .about("Generate shell integration scripts")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(
                    ClapCommand::new("init")
                        .about("Print shell integration for eval")
                        .arg(shell_arg()),
                )
                .subcommand(ClapCommand::new("title").hide(true)),
        )
        .subcommand(
            ClapCommand::new("open")
                .visible_alias("o")
                .about("Open a configured repository, file, or pull request in the browser")
                .arg(open_print_arg())
                .arg(open_repo_arg())
                .arg(repository_arg_definition().conflicts_with("repo"))
                .subcommand(
                    ClapCommand::new("file")
                        .about("Open a workspace file in GitHub")
                        .arg(open_file_path_arg())
                        .arg(open_file_line_arg())
                        .arg(open_print_arg()),
                )
                .subcommand(
                    ClapCommand::new("pr")
                        .visible_alias("pull-request")
                        .about("Open a pull request for the current repository")
                        .arg(open_pr_selector_arg())
                        .arg(open_commit_arg())
                        .arg(open_print_arg()),
                )
                .subcommand(
                    ClapCommand::new("prs")
                        .visible_alias("pull-requests")
                        .about("Open pull requests for a configured repository")
                        .arg(open_all_pull_requests_arg())
                        .arg(open_print_arg())
                        .arg(open_repo_arg())
                        .arg(repository_arg_definition().conflicts_with("repo")),
                ),
        )
        .subcommand(ClapCommand::new("check").about("Check repository and PR readiness"))
        .subcommand(
            ClapCommand::new("review")
                .about("Show pull requests needing your attention")
                .long_about(
                    "Show incoming reviews from GitHub and GitLab.com using each host's configured credentials. Set JX_GITLAB_TOKEN with read_api scope for GitLab.com. GitLab lists open merge requests awaiting your review, not ordinary assignments. Set include_unassigned = true in a GitLab project's repo review policy to also show ready merge requests with no reviewer. GitHub also includes assigned and previously reviewed pull requests under its existing visibility rules. Results are grouped by repository with longest-waiting reviews first.\n\nFetch live state by default, or use --cached for the last local inbox without contacting GitHub or GitLab. Dismissals are local; they do not submit or change reviews.",
                )
                .arg(dashboard_interactive_arg())
                .arg(dashboard_refresh_seconds_arg())
                .arg(review_cached_arg())
                .arg(review_format_arg())
                .arg(review_repo_filter_arg())
                .subcommand(
                    ClapCommand::new("dismiss")
                        .about("Hide a reviewed pull request until it needs your attention again")
                        .long_about("Hide a request locally until it needs your attention again. For GitLab.com, use the merge request URL, project!number, or an unambiguous !number. GitLab dismissals end when a new head, a new assignment, or a draft becoming ready is observed; approval conditions are GitHub-only. With --cached, use the last local inbox without contacting the host.")
                        .arg(review_dismiss_pull_request_arg())
                        .arg(review_dismiss_until_arg()),
                )
                .subcommand(
                    ClapCommand::new("dismissed")
                        .about("Show dismissed pull requests that are still hidden from review"),
                )
                .subcommand(
                    ClapCommand::new("history")
                        .about("Show GitHub pull request review history and visibility actions")
                        .arg(review_history_pull_request_arg()),
                )
                .subcommand(
                    ClapCommand::new("undismiss")
                        .about("Return a dismissed pull request to review")
                        .long_about("Return a dismissed request to review. Use the cached inbox when possible. For GitLab.com, use the merge request URL, project!number, or an unambiguous !number.")
                        .arg(review_dismiss_pull_request_arg()),
                ),
        )
        .subcommand(
            ClapCommand::new("prev-commit")
                .visible_alias("prev")
                .about("Move to the previous commit and show the surrounding chain"),
        )
        .subcommand(
            ClapCommand::new("next-commit")
                .visible_alias("next")
                .about("Move to the next commit and show the surrounding chain"),
        )
        .subcommand(
            ClapCommand::new("remote-status")
                .visible_alias("rs")
                .about("Compare cached remote trunks with GitHub and GitLab.com")
                .long_about(
                    "Compare cached remote trunks with GitHub and GitLab.com without fetching. Set JX_GITLAB_TOKEN with read_api scope for GitLab.com.\n\nBy default, remote-status checks the current repository. Pass a configured primary repository key to check that repository instead. Use -a/--all to scan configured primary repositories; optional positional filters match provider/owner/repo identities, so `solodov/` matches repositories owned by solodov. `--repo` remains a repeatable global-scan filter.",
                )
                .arg(remote_status_all_arg())
                .arg(remote_status_repo_arg())
                .arg(remote_status_changed_arg())
                .arg(remote_status_jobs_arg())
                .arg(remote_status_format_arg())
                .arg(remote_status_target_arg()),
        )
        .subcommand(
            ClapCommand::new("fetch")
                .visible_alias("f")
                .about("Fetch origin and rebase/repair the jj stack")
                .arg(fetch_all_arg())
                .arg(repository_arg_definition()),
        )
        .subcommand(
            ClapCommand::new("push")
                .about("Push a selected jj change or tracked bookmark state")
                .arg(push_revision_arg())
                .arg(tracked_arg()),
        )
        .subcommand(
            ClapCommand::new("sync")
                .about("Fetch origin and push repository, stack, or selected bookmark state")
                .long_about(
                    "Fetch origin and push repository, stack, or selected bookmark state.\n\nBy default, sync tracked bookmarks in the current repository, including setup/bootstrap behavior and configured trunk advancement. Trunk advancement drops private empty placeholders only when they block publishable local work. If origin's default branch and its upstream mirror are separate, local work follows its own base. Sync can fast-forward the fork's default branch but never pushes updates to the mirror. On GitLab.com, repository mode also updates metadata on existing merge requests using JX_GITLAB_TOKEN (api scope). Other GitLab hosts only sync Git bookmarks. Use -s/--stack to sync every bookmark in the current pull-request stack. Pass a jj revision or bookmark to sync one bookmarked target instead. Use -r/--repo to force repository mode explicitly. Use -a/--all to sync eligible primary repositories from configured layout roots without prompting; optional repository globs filter provider/owner/repo identities, so `example-owner/*` matches `github.com/example-owner/foo`.",
                )
                .arg(sync_all_arg())
                .arg(sync_repo_arg())
                .arg(sync_stack_arg())
                .arg(sync_rebase_arg())
                .arg(sync_revision_arg()),
        )
}

fn fork_command() -> ClapCommand {
    ClapCommand::new("fork")
        .about("Manage GitHub fork source synchronization")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            ClapCommand::new("sync")
                .about("Sync the local fork branch with its source repository")
                .long_about(
                    "Sync the local fork branch with its source repository.\n\nBy default, jx detects the GitHub fork source from origin, ensures an upstream remote exists for that source, fetches upstream and origin, rebases fork-only local branch commits onto upstream, then pushes the rewritten branch back to origin. If the local branch is simply behind upstream, jx fast-forwards it before pushing. Use --no-push to stop after the local branch update, --upstream-url to use an explicit source repository, and --fix-remotes to update an existing upstream remote that points elsewhere.",
                )
                .arg(fork_branch_arg())
                .arg(fork_upstream_arg())
                .arg(fork_upstream_url_arg())
                .arg(fork_fix_remotes_arg())
                .arg(fork_no_remote_setup_arg())
                .arg(fork_no_push_arg()),
        )
}

fn stack_command() -> ClapCommand {
    ClapCommand::new("stack")
        .visible_alias("sk")
        .about("Show, move, publish, or refresh repo-local pull request stack state")
        .long_about(
            "Show, move, publish, or refresh pull-request stacks.\n\nWithout a subcommand or move option, show the stack stored in .jx/stack.toml without contacting the hosting service.\n\nMoves use the current change and descendants unless --revision selects exact targets. Selected revisions default to trunk when no destination is given. Moves also sync affected PR branches unless --no-sync is set.",
        )
        .args_conflicts_with_subcommands(true)
        .group(
            ArgGroup::new("stack-move-target")
                .args(["onto", "trunk"])
                .multiple(false),
        )
        .group(
            ArgGroup::new("stack-move")
                .args(["onto", "trunk", "revision"])
                .multiple(true),
        )
        .arg(stack_interactive_arg())
        .arg(stack_move_revision_arg())
        .arg(stack_onto_arg())
        .arg(stack_trunk_arg())
        .arg(stack_no_sync_arg())
        .arg(open_print_arg().requires("interactive"))
        .subcommand(
            ClapCommand::new("show")
                .about("Show stored pull request stack state")
                .long_about(
                    "Show stored pull request stack state from .jx/stack.toml without contacting the hosting service.\n\nThis is the default when no stack subcommand is provided. It reports the last refreshed or PR-maintained stack snapshot.",
                ),
        )
        .subcommand(
            ClapCommand::new("open")
                .about("Select a cached pull request to open without refreshing the stack")
                .arg(open_print_arg()),
        )
        .subcommand(
            ClapCommand::new("refresh")
                .about("Rebuild stack state from local bookmarks and authored open PRs")
                .long_about(
                    "Rebuild stack metadata from local bookmarks and your authored open GitHub PRs.\n\nUpdate .jx/stack.toml and affected PR bases and descriptions. Does not push branches or create, close, or delete pull requests.",
                ),
        )
        .subcommand(
            ClapCommand::new("status")
                .about("Show trunk, check, and review status for pull request stacks")
                .long_about(
                    "Show checks and reviews for your open GitHub PRs and GitLab.com MRs, including requests without local bookmarks. Show local jj change aliases where available. Lag uses review activity on GitHub and time since opening on GitLab. Stacks with the oldest PRs appear first, with parents before children. Use -i to navigate the same table and refresh it from the dashboard.\n\nOn GitHub, show trunk freshness and refresh the local cache without changing GitHub PRs or pushing branches. With --all, scan configured repositories even without existing stack metadata.",
                )
                .arg(stack_status_all_arg())
                .arg(
                    Arg::new("everyone")
                        .long("everyone")
                        .action(ArgAction::SetTrue)
                        .help("Show open, non-draft PRs and MRs from all authors without updating local stack metadata")
                        .long_help("Show open, non-draft PRs and MRs from all authors without updating local stack metadata. Set JX_GITLAB_OVERLAP_REQUESTS=0 to use serial GitLab loading and make fewer API requests."),
                )
                .arg(stack_status_jobs_arg())
                .arg(stack_status_format_arg())
                .arg(dashboard_interactive_arg())
                .arg(dashboard_refresh_seconds_arg())
                .arg(stack_status_repo_filter_arg()),
        )
        .subcommand(
            ClapCommand::new("plan")
                .about("Preview the local stack neighbourhood for publishing")
                .long_about(
                    "Preview the local stack neighbourhood for publishing without contacting GitHub or mutating local state.\n\nWithout -r/--revision, jx plans the neighbourhood containing the working copy. With one or more -r/--revision revsets, jx shows the common-root neighbourhood and marks exactly the selected changes. Selected revisions must share one stack root.",
                )
                .arg(stack_plan_revision_arg()),
        )
        .subcommand(
            ClapCommand::new("publish")
                .visible_alias("pub")
                .about("Publish or update pull requests on GitHub or GitLab.com")
                .long_about(
                    "Publish or update pull requests on GitHub or GitLab.com.\n\nPublish the working-copy change by default, using surrounding stack changes only as context. Use --revision with commits, local bookmarks, revsets, or verified cached PR numbers for exact selections within one linear stack. Use --apply-to-stack to publish the full linear stack containing the working copy or one selected revision. A cached PR number selects its local bookmark's current commit, including in --draft and --ready selectors. Publish options affect the current or single selected PR unless --apply-to-stack broadens their scope. Stack-wide fix intent belongs to the final PR.\n\nLabel and fixes flags are GitHub-only. GitLab reviewers must be individual project members. The reviewer picker applies only to ready PRs after readiness overrides. Drafts keep existing reviewers and add any explicitly named with --reviewer. An all-draft selection skips the picker.",
                )
                .arg(stack_publish_revision_arg())
                .arg(task_id_arg())
                .arg(no_task_id_arg())
                .arg(label_arg())
                .arg(reviewer_arg())
                .arg(fixes_arg())
                .arg(ready_arg())
                .arg(draft_arg())
                .arg(apply_to_stack_arg())
                .arg(no_event_handlers_arg())
                .arg(readiness_only_arg()),
        )
        .subcommand(
            ClapCommand::new("close")
                .about("Close the PRs or MRs for selected changes and delete their bookmarks")
                .long_about("Close the request for @ by default, or select changes with -r. Deletes each linked bookmark locally and on origin without abandoning commits. Refuses branches still targeted by open requests. Prompts before closing unless --yes is passed.")
                .arg(stack_publish_revision_arg())
                .arg(Arg::new("dismiss").long("dismiss").action(ArgAction::SetTrue).help("Also hide the closed rows from your stack status"))
                .arg(Arg::new("expect-request").long("expect-request").value_name("PR_URL").help("Require the selected revision to map to this exact request")),
        )
        .subcommand(ClapCommand::new("dismiss").about("Hide a closed or merged request from personal stack status").arg(stack_dismiss_url()))
        .subcommand(ClapCommand::new("undismiss").about("Restore a dismissed request to personal stack status").arg(stack_dismiss_url()))
        .subcommand(ClapCommand::new("dismissed").about("List locally dismissed stack requests"))
        .subcommand(
            ClapCommand::new("complete-reviewers")
                .hide(true)
                .arg(reviewer_completion_prefix_arg()),
        )
}

fn stack_dismiss_url() -> Arg {
    Arg::new("url")
        .value_name("PR_URL")
        .required(true)
        .help("Exact PR or MR URL on the current origin")
}

fn yes_arg() -> Arg {
    Arg::new("yes")
        .short('y')
        .long("yes")
        .global(true)
        .action(ArgAction::SetTrue)
        .help("Answer yes to confirmation prompts")
}

fn clone_repository_arg() -> Arg {
    Arg::new("repository")
        .value_name("REPOSITORY")
        .required(true)
        .help("Repository shorthand, repo from a layout prefix, or URL to clone or locate")
}

fn clone_locate_arg() -> Arg {
    Arg::new("locate")
        .long("locate")
        .action(ArgAction::SetTrue)
        .conflicts_with("destination")
        .help("Print the existing layout checkout path for REPOSITORY without cloning")
}

fn clone_destination_arg() -> Arg {
    Arg::new("destination")
        .value_name("DESTINATION")
        .value_parser(clap::value_parser!(PathBuf))
        .help("Override the configured layout destination")
}

fn workspace_name_arg() -> Arg {
    Arg::new("name")
        .value_name("NAME")
        .required(true)
        .help("Workspace name to manage")
}

fn work_shell_cd_target_arg() -> Arg {
    Arg::new("shell-cd-target")
        .long("shell-cd-target")
        .hide(true)
        .action(ArgAction::SetTrue)
}

fn work_child_arg() -> Arg {
    Arg::new("child")
        .long("child")
        .action(ArgAction::SetTrue)
        .help("Record the current workspace as this new workspace's parent")
}

fn workspace_revision_arg() -> Arg {
    Arg::new("revision")
        .short('r')
        .long("revision")
        .value_name("REVISION")
        .help("Create the workspace working-copy change on the selected revision")
}

fn work_all_arg() -> Arg {
    Arg::new("all")
        .short('a')
        .long("all")
        .action(ArgAction::SetTrue)
        .help("List global work locations from configured layout roots")
}

fn work_prefix_arg() -> Arg {
    Arg::new("prefix")
        .long("prefix")
        .value_name("PREFIX")
        .help("Filter global work-location keys by prefix")
}

fn work_repositories_arg() -> Arg {
    Arg::new("repositories")
        .long("repositories")
        .action(ArgAction::SetTrue)
        .conflicts_with("workspaces")
        .help("Complete only primary repository keys")
}

fn workspaces_arg() -> Arg {
    Arg::new("workspaces")
        .long("workspaces")
        .hide(true)
        .action(ArgAction::SetTrue)
        .conflicts_with("repositories")
}

fn work_navigation_arg() -> Arg {
    Arg::new("navigation")
        .long("navigation")
        .hide(true)
        .action(ArgAction::SetTrue)
}

fn work_complete_format_arg() -> Arg {
    Arg::new("format")
        .long("format")
        .value_name("FORMAT")
        .default_value("simple")
        .value_parser(["simple", "picker"])
        .hide(true)
}

fn work_info_format_arg() -> Arg {
    Arg::new("format")
        .long("format")
        .value_name("FORMAT")
        .default_value("human")
        .value_parser(["human", "json"])
        .help("Select work info output format")
}

fn work_key_arg() -> Arg {
    Arg::new("key")
        .value_name("KEY")
        .required(true)
        .help("Work-location key such as `repo` or `repo@workspace`")
}

fn shell_arg() -> Arg {
    Arg::new("shell")
        .value_name("SHELL")
        .required(true)
        .help("Shell to initialize; currently supports `bash`")
}

fn task_id_arg() -> Arg {
    Arg::new("task-id")
        .short('t')
        .long("task-id")
        .value_name("TASK_ID")
        .help("Associate a task identifier with generated workspace or PR bookmark names")
}

fn project_arg() -> Arg {
    Arg::new("project")
        .short('p')
        .long("project")
        .value_name("PROJECT")
        .help("Store this project key in workspace metadata")
}

fn no_task_id_arg() -> Arg {
    Arg::new("no-task-id")
        .long("no-task-id")
        .action(ArgAction::SetTrue)
        .conflicts_with("task-id")
        .help("Ignore workspace metadata task IDs when generating a pull request bookmark")
}

fn stack_publish_revision_arg() -> Arg {
    Arg::new("revision")
        .short('r')
        .long("revision")
        .value_name("REVISION_OR_PR")
        .action(ArgAction::Append)
        .help("Publish exactly the selected jj revision, local bookmark, revset, or cached PR number; repeat for multiple selections")
}

fn status_revision_arg() -> Arg {
    Arg::new("revision")
        .short('r')
        .long("revision")
        .value_name("COMMIT_OR_BOOKMARK")
        .help("Show a specific jj revision, local bookmark, or revset instead of the working copy")
}

fn stack_plan_revision_arg() -> Arg {
    Arg::new("revision")
        .short('r')
        .long("revision")
        .value_name("REVSET")
        .action(ArgAction::Append)
        .help("Plan exactly the selected jj revset; repeat for multiple revsets")
}

fn open_commit_arg() -> Arg {
    Arg::new("commit")
        .short('c')
        .long("commit")
        .value_name("COMMIT_OR_BOOKMARK")
        .conflicts_with("selector")
        .help("Open the pull request for a specific jj revision or local bookmark")
}

fn open_file_path_arg() -> Arg {
    Arg::new("path")
        .value_name("PATH[:LINE]")
        .required(true)
        .help("Open this workspace-relative or absolute file path in GitHub")
}

fn open_file_line_arg() -> Arg {
    Arg::new("line")
        .value_name("LINE")
        .value_parser(clap::value_parser!(u64).range(1..))
        .help("Open the file anchored to this one-based line number")
}

fn open_pr_selector_arg() -> Arg {
    Arg::new("selector")
        .value_name("COMMIT_OR_BOOKMARK")
        .conflicts_with("commit")
        .help("Open the pull request for a specific jj revision or local bookmark")
}

fn stack_interactive_arg() -> Arg {
    Arg::new("interactive")
        .short('i')
        .long("interactive")
        .action(ArgAction::SetTrue)
        .conflicts_with_all(["onto", "trunk", "no-sync"])
        .help("Select a stored pull request from the stack and open it")
}

fn stack_move_revision_arg() -> Arg {
    Arg::new("revision")
        .short('r')
        .long("revision")
        .value_name("REVSET")
        .action(ArgAction::Append)
        .conflicts_with("interactive")
        .help("Move exact selected jj revisions; repeat for multiple revsets, and omit a target to move onto trunk")
}

fn stack_onto_arg() -> Arg {
    Arg::new("onto")
        .short('o')
        .long("onto")
        .value_name("COMMIT_OR_BOOKMARK")
        .conflicts_with_all(["interactive", "trunk"])
        .help("Move the selected change and descendants onto a commit, change, or bookmark target, then sync")
}

fn stack_trunk_arg() -> Arg {
    Arg::new("trunk")
        .short('t')
        .long("trunk")
        .action(ArgAction::SetTrue)
        .conflicts_with_all(["interactive", "onto"])
        .help("Move the selected change and descendants onto trunk, then sync")
}

fn stack_no_sync_arg() -> Arg {
    Arg::new("no-sync")
        .long("no-sync")
        .action(ArgAction::SetTrue)
        .requires("stack-move")
        .help("Move locally without fetching, pushing, or updating PRs or MRs")
}

fn stack_status_all_arg() -> Arg {
    Arg::new("all")
        .short('a')
        .long("all")
        .action(ArgAction::SetTrue)
        .help("Check pull request stack status across configured primary repositories")
}

fn stack_status_jobs_arg() -> Arg {
    Arg::new("jobs")
        .short('j')
        .long("jobs")
        .value_name("N")
        .default_value("8")
        .value_parser(clap::value_parser!(usize))
        .help("Limit concurrent repository status checks for --all")
}

fn stack_status_format_arg() -> Arg {
    Arg::new("format")
        .long("format")
        .value_name("FORMAT")
        .default_value("human")
        .value_parser(["human", "json"])
        .help("Select stack status output format")
}

fn review_format_arg() -> Arg {
    Arg::new("format")
        .long("format")
        .value_name("FORMAT")
        .default_value("human")
        .value_parser(["human", "json", "json-v2"])
        .help("Use human output, GitHub JSON v1, or multi-host JSON v2")
}

fn review_cached_arg() -> Arg {
    Arg::new("cached")
        .long("cached")
        .action(ArgAction::SetTrue)
        .help("Use the locally stored review inbox for display or dismissal without contacting the host")
}

fn stack_status_repo_filter_arg() -> Arg {
    Arg::new("repository-filter")
        .value_name("REPO_GLOB")
        .num_args(0..)
        .requires("all")
        .help("Filter provider/owner/repo identities when --all is set")
}

fn dashboard_interactive_arg() -> Arg {
    Arg::new("interactive")
        .short('i')
        .long("interactive")
        .action(ArgAction::SetTrue)
        .help("Open a live dashboard (? for keybindings)")
        .long_help("Keep the live request list open and refresh periodically. Press ? for current keybindings.\n\nCustomize keys in global [ui.dashboard.keys] and manual actions in repo.review_actions or repo.stack_status_actions. In stack status, {pr_url} and {pr_number} also refer to GitLab merge requests. Actions are non-interactive; repository-local actions require confirmation. Actions do not trigger a reload unless on_success requests \"refresh\" or \"refresh-local\". Action progress includes the configured reload. Failed refreshes keep the previous list and report an error in the status line. Command output and refresh details are captured in ~/.local/state/jx/jx-actions.log (XDG_STATE_HOME and JX_ACTION_LOG are supported). Diagnostic logs rotate automatically, with older output retained in numbered archives.")
}

fn dashboard_refresh_seconds_arg() -> Arg {
    Arg::new("refresh-seconds")
        .long("refresh-seconds")
        .value_name("SECONDS")
        .default_value("300")
        .value_parser(clap::value_parser!(u64).range(1..))
        .help("Seconds between interactive dashboard refreshes")
}

fn dashboard_refresh_seconds(matches: &ArgMatches) -> Result<u64, clap::Error> {
    matches
        .get_one::<u64>("refresh-seconds")
        .copied()
        .ok_or_else(|| clap::Error::raw(ErrorKind::InvalidValue, "refresh interval is required"))
}

fn review_repo_filter_arg() -> Arg {
    Arg::new("repository-filter")
        .value_name("REPO_GLOB")
        .num_args(0..)
        .help("Filter the review inbox by configured key or provider/owner/repo glob")
}

fn review_dismiss_pull_request_arg() -> Arg {
    Arg::new("pull-request")
        .value_name("PR")
        .required(true)
        .help(
        "Pull request number, repo#number suffix, owner/repo#number, or URL to dismiss from review",
    )
}

fn review_dismiss_until_arg() -> Arg {
    Arg::new("until")
        .long("until")
        .value_name("CONDITION")
        .help("Dismiss until a condition is met: peer-approval or approval:USER")
}

fn review_history_pull_request_arg() -> Arg {
    Arg::new("pull-request")
        .value_name("PR")
        .required(true)
        .help("Pull request number, repo#number suffix, owner/repo#number, or URL to inspect")
}

fn fork_branch_arg() -> Arg {
    Arg::new("branch")
        .long("branch")
        .value_name("BRANCH")
        .help("Local fork branch to sync; defaults to the source default branch, then main")
}

fn fork_upstream_arg() -> Arg {
    Arg::new("upstream")
        .long("upstream")
        .value_name("REMOTE")
        .default_value("upstream")
        .help("Remote name for the source repository")
}

fn fork_upstream_url_arg() -> Arg {
    Arg::new("upstream-url")
        .long("upstream-url")
        .value_name("URL")
        .help("Explicit GitHub source remote URL instead of GitHub fork detection")
}

fn fork_fix_remotes_arg() -> Arg {
    Arg::new("fix-remotes")
        .long("fix-remotes")
        .action(ArgAction::SetTrue)
        .help("Update an existing upstream remote when it points to a different target")
}

fn fork_no_remote_setup_arg() -> Arg {
    Arg::new("no-remote-setup")
        .long("no-remote-setup")
        .action(ArgAction::SetTrue)
        .conflicts_with("fix-remotes")
        .help("Validate existing remotes without adding or updating them")
}

fn fork_no_push_arg() -> Arg {
    Arg::new("no-push")
        .long("no-push")
        .action(ArgAction::SetTrue)
        .help("Update the local fork branch without pushing it to origin")
}

fn remote_status_all_arg() -> Arg {
    Arg::new("all")
        .short('a')
        .long("all")
        .action(ArgAction::SetTrue)
        .help("Check every primary repository in configured layout roots, optionally filtered by provider/owner/repo patterns")
}

fn fetch_all_arg() -> Arg {
    Arg::new("all")
        .short('a')
        .long("all")
        .action(ArgAction::SetTrue)
        .conflicts_with("repository")
        .help("Fetch every safe primary repository in configured layout roots")
}

fn sync_all_arg() -> Arg {
    Arg::new("all")
        .short('a')
        .long("all")
        .action(ArgAction::SetTrue)
        .conflicts_with_all(["repo", "stack"])
        .help("Sync every eligible primary repository in configured layout roots, optionally filtered by provider/owner/repo globs")
}

fn sync_repo_arg() -> Arg {
    Arg::new("repo")
        .short('r')
        .long("repo")
        .action(ArgAction::SetTrue)
        .conflicts_with_all(["all", "stack", "target"])
        .help("Sync all tracked bookmarks in the current repository")
}

fn sync_stack_arg() -> Arg {
    Arg::new("stack")
        .short('s')
        .long("stack")
        .action(ArgAction::SetTrue)
        .conflicts_with_all(["all", "repo", "target"])
        .help("Sync every bookmark in the current pull-request stack")
}

fn sync_rebase_arg() -> Arg {
    Arg::new("rebase")
        .short('R')
        .long("rebase")
        .action(ArgAction::SetTrue)
        .help("Rebase local stacks even when config would preserve green PR heads")
}

fn sync_revision_arg() -> Arg {
    Arg::new("target")
        .value_name("COMMIT_OR_BOOKMARK_OR_REPO_GLOB")
        .num_args(0..)
        .conflicts_with_all(["repo", "stack"])
        .help("Sync one bookmarked jj revision, or filter provider/owner/repo identities when --all is set")
}

fn repository_arg_definition() -> Arg {
    Arg::new("repository")
        .value_name("REPOSITORY")
        .help("Run against a configured primary repository key")
}

fn remote_status_target_arg() -> Arg {
    Arg::new("target")
        .value_name("REPOSITORY_OR_REPO_GLOB")
        .num_args(0..)
        .conflicts_with("repo")
        .help("Run one configured repository by key, or filter provider/owner/repo identities when --all is set")
}

fn remote_status_repo_arg() -> Arg {
    Arg::new("repo")
        .long("repo")
        .value_name("GLOB")
        .action(ArgAction::Append)
        .help("Check matching configured repository keys; repeat for multiple filters")
}

fn open_repo_arg() -> Arg {
    Arg::new("repo")
        .long("repo")
        .value_name("GLOB")
        .action(ArgAction::Append)
        .help("Open matching configured repository keys; repeat for multiple filters")
}

fn open_print_arg() -> Arg {
    Arg::new("print")
        .long("print")
        .action(ArgAction::SetTrue)
        .help("Print resolved URLs instead of opening the browser")
}

fn open_all_pull_requests_arg() -> Arg {
    Arg::new("all")
        .short('a')
        .long("all")
        .action(ArgAction::SetTrue)
        .help("Show all open pull requests instead of only pull requests authored by you")
}

fn remote_status_changed_arg() -> Arg {
    Arg::new("changed")
        .short('c')
        .long("changed")
        .action(ArgAction::SetTrue)
        .help("Show only repositories with remote or local changes")
}

fn remote_status_jobs_arg() -> Arg {
    Arg::new("jobs")
        .short('j')
        .long("jobs")
        .value_name("N")
        .default_value("8")
        .value_parser(clap::value_parser!(usize))
        .help("Limit concurrent repository checks for global remote status")
}

fn remote_status_format_arg() -> Arg {
    Arg::new("format")
        .long("format")
        .value_name("FORMAT")
        .default_value("human")
        .value_parser(["human", "json"])
        .help("Select remote-status output format")
}

fn push_revision_arg() -> Arg {
    Arg::new("revision")
        .short('r')
        .long("revision")
        .value_name("COMMIT_OR_BOOKMARK")
        .conflicts_with("tracked")
        .help("Push a specific jj revision or local bookmark instead of the working copy")
}

fn diff_revision_arg() -> Arg {
    Arg::new("revision")
        .short('r')
        .long("revision")
        .value_name("COMMIT_OR_BOOKMARK")
        .help("Show the diff for a specific jj revision or local bookmark instead of the working copy")
}

fn tracked_arg() -> Arg {
    Arg::new("tracked")
        .long("tracked")
        .action(ArgAction::SetTrue)
        .help("Push all tracked origin bookmarks, including deleted bookmarks")
}

fn no_tests_arg() -> Arg {
    Arg::new("no-tests")
        .short('n')
        .long("no-tests")
        .action(ArgAction::SetTrue)
        .help("Exclude test files from the selected diff")
}

fn diff_tool_arg() -> Arg {
    Arg::new("tool")
        .long("tool")
        .value_name("TOOL")
        .help("Use a configured jx diff tool")
}

fn diff_path_arg() -> Arg {
    Arg::new("path")
        .value_name("PATH")
        .num_args(0..)
        .help("Limit the diff to one or more file paths")
}

fn diff_tool_args_arg() -> Arg {
    Arg::new("tool-args")
        .value_name("TOOL_ARG")
        .num_args(0..)
        .last(true)
        .allow_hyphen_values(true)
        .help("Append arguments to the selected diff tool after `--`")
}

fn label_arg() -> Arg {
    Arg::new("label")
        .short('l')
        .long("label")
        .value_name("LABEL")
        .action(ArgAction::Append)
        .help("Apply a label to the current or single selected pull request; repeat for multiple labels")
}

fn reviewer_arg() -> Arg {
    Arg::new("reviewer")
        .short('R')
        .long("reviewer")
        .value_name("REVIEWER")
        .action(ArgAction::Append)
        .help("Select a user (or a GitHub org/team); repeat as needed. Adds to existing reviewers on drafts")
}

fn fixes_arg() -> Arg {
    Arg::new("fixes")
        .short('F')
        .long("fixes")
        .value_name("WORK_ID")
        .num_args(0..=1)
        .default_missing_value("")
        .action(ArgAction::Append)
        .help("Record that the current or single selected pull request fixes WORK_ID; omit WORK_ID to fix the attached work ID")
}

fn reviewer_completion_prefix_arg() -> Arg {
    Arg::new("prefix")
        .long("prefix")
        .value_name("PREFIX")
        .hide(true)
        .help("Filter configured reviewer names by prefix")
}

fn ready_arg() -> Arg {
    Arg::new("ready")
        .long("ready")
        .value_name("REVSET")
        .num_args(0..=1)
        .require_equals(true)
        .default_missing_value("")
        .action(ArgAction::Append)
        .help("Mark the current or single selected pull request, or only REVSET, ready for review")
}

fn draft_arg() -> Arg {
    Arg::new("draft")
        .short('d')
        .long("draft")
        .value_name("REVSET")
        .num_args(0..=1)
        .require_equals(true)
        .default_missing_value("")
        .action(ArgAction::Append)
        .help("Mark the current or single selected pull request, or only REVSET, as draft")
}

fn readiness_only_arg() -> Arg {
    Arg::new("readiness-only")
        .long("readiness-only")
        .value_name("PR_URL")
        .requires("yes")
        .conflicts_with_all(["revision", "task-id", "no-task-id", "label", "reviewer", "fixes", "apply-to-stack", "no-event-handlers"])
        .help("With --yes and --ready or --draft, change only the readiness of an existing request you authored")
}

fn apply_to_stack_arg() -> Arg {
    Arg::new("apply-to-stack")
        .short('A')
        .long("apply-to-stack")
        .action(ArgAction::SetTrue)
        .help("Publish the full stack for the current or single selected change and apply intent to all published PRs")
}

fn no_event_handlers_arg() -> Arg {
    Arg::new("no-event-handlers")
        .long("no-event-handlers")
        .action(ArgAction::SetTrue)
        .help("Disable configured repository event handlers for this pull request")
}
