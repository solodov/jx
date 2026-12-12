use jj_lib::{
    config::StackedConfig, ref_name::WorkspaceName, settings::UserSettings, workspace::Workspace,
};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

#[test]
fn version_reports_the_package_version_without_loading_a_repository() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .arg("--version")
        .current_dir(directory.path())
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        concat!("jx ", env!("CARGO_PKG_VERSION"), "\n")
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn root_help_uses_operator_facing_command_descriptions() {
    // Verifies: Root help uses operator-facing command descriptions.
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .arg("--help")
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    assert!(stdout.contains("Show a jj diff"));
    assert!(stdout.contains("status"));
    assert!(stdout.contains("st"));
    assert!(stdout.contains("Show jj commit status with description"));
    assert!(stdout.contains("work"));
    assert!(stdout.contains("Manage layout workspaces"));
    assert!(stdout.contains("Check repository and PR readiness"));
    assert!(stdout.contains("remote-status"));
    assert!(stdout.contains("rs"));
    assert!(stdout.contains("Compare cached remote trunks with GitHub and GitLab.com"));
    assert!(stdout.contains("Fetch origin and rebase/repair the jj stack"));
    assert!(stdout.contains("stack"));
    assert!(stdout.contains("sk"));
    assert!(!stdout.contains("rebase-on-trunk"));
    assert!(!stdout.contains("Rebase jj source revisions onto origin trunk"));
    assert!(stdout.contains("Push a selected jj change or tracked bookmark state"));
    assert!(stdout.contains("Fetch origin and push repository, stack, or selected bookmark state"));
    assert!(stdout.contains("Show, move, publish, or refresh repo-local pull request stack state"));
    assert!(output.stderr.is_empty());
}

#[test]
fn diff_help_documents_test_filter_and_tool_without_loading_repo() {
    // Verifies: Diff help documents its focused options without loading repository state.
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .args(["diff", "--help"])
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    assert!(stdout.contains("Show a jj diff"));
    assert!(stdout.contains("--revision"));
    assert!(stdout.contains("-r"));
    assert!(stdout.contains("COMMIT_OR_BOOKMARK"));
    assert!(stdout.contains("--no-tests"));
    assert!(stdout.contains("Exclude test files from the selected diff"));
    assert!(stdout.contains("--tool"));
    assert!(stdout.contains("Use a configured jx diff tool"));
    assert!(stdout.contains("TOOL_ARG"));
    assert!(stdout.contains("Append arguments to the selected diff tool"));
    assert!(output.stderr.is_empty());
}

#[test]
fn work_help_documents_workspace_group_without_loading_repo() {
    // Verifies: Workspace help describes the command group without loading repository state.
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .args(["work", "--help"])
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    assert!(stdout.contains("Manage layout workspaces"));
    assert!(stdout
        .contains("Without a subcommand, list jj workspaces and roots (same as `jx work list`)."));
    assert!(stdout.contains("add"));
    assert!(stdout.contains("list"));
    assert!(stdout.contains("trunk"));
    assert!(stdout.contains("delete"));
    assert!(output.stderr.is_empty());
}

#[test]
fn status_help_explains_commit_status_without_loading_repo() {
    // Verifies: Status help explains the shared commit status block without loading repository state.
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .args(["status", "--help"])
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    assert!(stdout.contains("Show jj commit status with description"));
    assert!(stdout.contains("--revision"));
    assert!(stdout.contains("Show a specific jj revision, local bookmark, or revset"));
    assert!(stdout.contains("COMMIT_OR_BOOKMARK"));
    assert!(output.stderr.is_empty());
}

#[test]
fn fetch_help_explains_stack_update_without_loading_repo() {
    // Verifies: Fetch help explains the stack update without loading repository state.
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .args(["fetch", "--help"])
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    assert!(stdout.contains("Fetch origin and rebase/repair the jj stack"));
    assert!(output.stderr.is_empty());
}

#[test]
fn push_help_documents_revision_and_tracked_modes_without_loading_repo() {
    // Verifies: Push help documents selected-revision and tracked-bookmark modes.
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .args(["push", "--help"])
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    assert!(stdout.contains("Push a selected jj change or tracked bookmark state"));
    assert!(stdout.contains("--revision"));
    assert!(stdout.contains("-r"));
    assert!(stdout.contains("COMMIT_OR_BOOKMARK"));
    assert!(stdout.contains("Push a specific jj revision or local bookmark"));
    assert!(stdout.contains("--tracked"));
    assert!(stdout.contains("including deleted"));
    assert!(output.stderr.is_empty());
}

#[test]
fn sync_help_explains_fetch_then_push_without_loading_repo() {
    // Verifies: Sync help documents repository, stack, selected-target, and global modes.
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .args(["sync", "--help"])
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    assert!(stdout.contains("Fetch origin and push repository, stack, or selected bookmark state"));
    assert!(stdout.contains("COMMIT_OR_BOOKMARK_OR_REPO_GLOB"));
    assert!(stdout.contains("filter provider/owner/repo identities"));
    assert!(stdout.contains("--repo"));
    assert!(stdout.contains("Sync all tracked bookmarks in the current repository"));
    assert!(stdout.contains("--stack"));
    assert!(stdout.contains("Sync every bookmark in the current pull-request stack"));
    assert!(stdout.contains("--all"));
    assert!(stdout.contains("Sync every eligible primary repository"));
    assert!(stdout.contains("provider/owner/repo globs"));
    assert!(!stdout.contains("current workspace is safe for global mutation"));
    assert!(output.stderr.is_empty());
}

#[test]
fn stack_plan_help_documents_revision_without_loading_repo() {
    // Verifies: Stack plan help documents read-only neighbourhood planning.
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .args(["stack", "plan", "--help"])
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    assert!(stdout.contains("Preview the local stack neighbourhood for publishing"));
    assert!(stdout.contains("without contacting GitHub"));
    assert!(stdout.contains("mutating local"));
    assert!(stdout.contains("--revision"));
    assert!(stdout.contains("Plan exactly the selected jj revset"));
    assert!(stdout.contains("REVSET"));
}

#[test]
fn stack_publish_help_documents_task_id_and_revision_without_loading_repo() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .current_dir(directory.path())
        .args(["stack", "publish", "--help"])
        .output()
        .expect("run jx binary");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is utf-8");
    let help = stdout.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(help.contains("Publish or update pull requests on GitHub or GitLab.com"));
    assert!(stdout.contains("--task-id"));
    assert!(help.contains("Associate a task identifier with generated workspace or PR bookmark"));
    assert!(stdout.contains("TASK_ID"));
    assert!(stdout.contains("--revision"));
    assert!(help.contains(
        "Publish exactly the selected jj revision, local bookmark, revset, or cached PR"
    ));
    assert!(stdout.contains("REVISION_OR_PR"));
    assert!(help.contains("local bookmark's current commit"));
    assert!(help.contains("Label and fixes flags are GitHub-only."));
    assert!(help.contains("GitLab reviewers must be individual project members."));
    assert!(stdout.contains("--draft"));
    assert!(stdout.contains("--ready"));
}

#[test]
fn remote_status_fails_when_origin_is_missing() {
    // Verifies: Remote status fails when origin is missing.
    let workspace = TestWorkspace::new();

    let output = Command::new(env!("CARGO_BIN_EXE_jx"))
        .arg("remote-status")
        .current_dir(workspace.path())
        .output()
        .expect("run jx binary");

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8(output.stderr)
        .expect("stderr is utf-8")
        .contains("fixed `origin` remote is missing"));
}

struct TestWorkspace {
    root: PathBuf,
}

impl TestWorkspace {
    fn new() -> Self {
        let unique = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("jx-cli-test-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).expect("create workspace root");
        let settings = UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None)
            .expect("test settings");
        pollster::block_on(Workspace::init_internal_git(
            &settings,
            &root,
            WorkspaceName::DEFAULT,
            gix::hash::Kind::Sha1,
        ))
        .expect("initialize jj workspace");
        Self { root }
    }

    fn path(&self) -> PathBuf {
        self.root.clone()
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
