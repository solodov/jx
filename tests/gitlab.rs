use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};

const GITLAB_REMOTE: &str = "https://gitlab.company.test/platform/backend/api.git";

#[test]
fn clones_a_nested_gitlab_project_through_jj_without_an_api_token() {
    let fixture = GitLabCheckout::new();
    assert!(fixture.checkout.join(".jj").is_dir());
    let remotes = succeeded(
        fixture
            .command("jj")
            .current_dir(&fixture.checkout)
            .env_remove("GIT_CONFIG_GLOBAL")
            .args(["git", "remote", "list"])
            .output()
            .unwrap(),
    );
    assert!(remotes.contains(GITLAB_REMOTE), "{remotes}");
}

#[test]
fn sync_rebases_unpublished_gitlab_work_and_preserves_pending_edits() {
    let fixture = GitLabCheckout::new();
    succeeded(fixture.jj(&["describe", "-m", "Local work"]));
    let change = fixture.rev("@", "change_id");
    fs::write(fixture.checkout.join("draft.txt"), "pending local edit\n").unwrap();
    let trunk = fixture.commit_upstream("upstream.txt", "new upstream file\n");

    let stdout = succeeded(fixture.sync(&[]));

    assert!(
        stdout.contains("Synced locally: origin/main (no branches pushed)"),
        "{stdout}"
    );
    assert!(stdout.contains("Local work"), "{stdout}");
    assert_eq!(fixture.rev("main@origin", "commit_id"), trunk);
    assert_eq!(fixture.rev("@-", "commit_id"), trunk);
    assert_eq!(fixture.rev("@", "change_id"), change);
    assert_eq!(
        succeeded(fixture.jj(&["file", "show", "-r", "@", "draft.txt"])),
        "pending local edit\n"
    );
    assert_eq!(
        fs::read_to_string(fixture.checkout.join("upstream.txt")).unwrap(),
        "new upstream file\n"
    );
    fixture.assert_no_push();
}

#[test]
fn sync_surfaces_gitlab_rebase_conflicts_and_does_not_push_published_branches() {
    let fixture = GitLabCheckout::new();
    succeeded(fixture.jj(&["describe", "-m", "Local conflicting edit"]));
    fs::write(fixture.checkout.join("shared.txt"), "local\n").unwrap();
    let branch = "jx/published";
    succeeded(fixture.jj(&["bookmark", "create", branch, "-r", "@"]));
    succeeded(fixture.jj(&["git", "push", "-b", branch]));
    let published = fixture.git(&["rev-parse", branch]);
    let change = fixture.rev("@", "change_id");
    let metadata = fixture.checkout.join(".jx/gitlab");
    fs::create_dir_all(&metadata).unwrap();
    fs::write(metadata.join(".gitignore"), "*\n").unwrap();
    fs::write(
        metadata.join("stack.toml"),
        format!(
            r#"
host = "gitlab.company.test"
project = "platform/backend/api"
project_id = 42
[branches."{branch}"]
change_id = "{change}"
target_branch = "main"
pushed_commit = "{}"
iid = 9
"#,
            published.trim()
        ),
    )
    .unwrap();
    let trunk = fixture.commit_upstream("shared.txt", "remote\n");

    let output = fixture.sync(&[]);
    let stdout = String::from_utf8(output.stdout).unwrap();

    assert_eq!(
        output.status.code(),
        Some(1),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("Local conflicting edit (conflicted)"),
        "{stdout}"
    );
    assert_eq!(fixture.rev("@-", "commit_id"), trunk);
    assert_eq!(fixture.rev("@", "if(conflict, \"yes\")"), "yes");
    assert_eq!(fixture.git(&["rev-parse", branch]), published);
    fixture.assert_no_push();
}

#[test]
fn stack_publish_requires_credentials_explicitly_bound_to_the_origin_host() {
    let fixture = GitLabCheckout::new();
    let output = fixture
        .command(env!("CARGO_BIN_EXE_jx"))
        .current_dir(&fixture.checkout)
        .env("JX_GITLAB_HOST", "other.company.test")
        .env("JX_GITLAB_TOKEN", "fake-private-token")
        .args(["stack", "publish", "--yes"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains("Set JX_GITLAB_HOST to `gitlab.company.test`"),
        "{stderr}"
    );
    assert!(!stderr.contains("fake-private-token"));
    assert!(!fixture.checkout.join(".jx/gitlab").exists());
}

#[test]
fn review_routes_by_configured_origin_or_named_source_without_contacting_github() {
    let fixture = GitLabCheckout::new();
    let from_checkout = fixture
        .command(env!("CARGO_BIN_EXE_jx"))
        .current_dir(&fixture.checkout)
        .args(["review"])
        .output()
        .unwrap();
    assert!(!from_checkout.status.success());
    let stderr = String::from_utf8_lossy(&from_checkout.stderr);
    assert!(
        stderr.contains("Set JX_GITLAB_HOST to `gitlab.company.test`"),
        "{stderr}"
    );

    let from_home = fixture
        .command(env!("CARGO_BIN_EXE_jx"))
        .env("JX_GITLAB_HOST", "gitlab.company.test")
        .args(["review", "--source", "work"])
        .output()
        .unwrap();
    assert!(!from_home.status.success());
    let stderr = String::from_utf8_lossy(&from_home.stderr);
    assert!(stderr.contains("Set JX_GITLAB_TOKEN"), "{stderr}");

    let unsupported = fixture
        .command(env!("CARGO_BIN_EXE_jx"))
        .args(["review", "--source", "work", "--cached"])
        .output()
        .unwrap();
    assert!(!unsupported.status.success());
    let stderr = String::from_utf8_lossy(&unsupported.stderr);
    assert!(
        stderr.contains("GitLab review supports only the live inbox"),
        "{stderr}"
    );
}

#[test]
fn gitlab_sync_requires_explicit_override_for_ci_gated_rebase() {
    let fixture = GitLabCheckout::new();
    let config = fixture.config_home().join("jx/config.toml");
    let mut contents = fs::read_to_string(&config).unwrap();
    contents.push_str(
        r#"
[[repo.rules]]
repo = "platform/backend/*"
[repo.rules.sync]
rebase_strategy = "stack_green_pull_requests"
"#,
    );
    fs::write(config, contents).unwrap();
    let old_trunk = fixture.rev("main@origin", "commit_id");
    let new_trunk = fixture.commit_upstream("upstream.txt", "new upstream file\n");

    let output = fixture.sync(&[]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("jx sync --rebase"));
    assert_eq!(fixture.rev("main@origin", "commit_id"), old_trunk);

    succeeded(fixture.sync(&["--rebase"]));
    assert_eq!(fixture.rev("main@origin", "commit_id"), new_trunk);
    fixture.assert_no_push();
}

struct GitLabCheckout {
    home: tempfile::TempDir,
    upstream: PathBuf,
    checkout: PathBuf,
}

impl GitLabCheckout {
    /// Uses a Git URL rewrite so the fixtures exercise real jj transport without network access.
    fn new() -> Self {
        let home = tempfile::tempdir().expect("test home");
        let fixture = Self {
            upstream: home.path().join("upstream"),
            checkout: home
                .path()
                .join("src/gitlab.company.test/platform/backend/api"),
            home,
        };
        fs::create_dir(&fixture.upstream).unwrap();
        fixture.git(&["init", "--initial-branch=main"]);
        fixture.commit_upstream("shared.txt", "base\n");
        let config_home = fixture.config_home();
        fs::create_dir_all(config_home.join("jx")).unwrap();
        fs::write(
            config_home.join("jx/config.toml"),
            r#"
[[layout.sources]]
name = "work"
provider = "gitlab"
host = "gitlab.company.test"
clone_url = "https"
"#,
        )
        .unwrap();
        fs::write(
            fixture.home.path().join("gitconfig"),
            format!(
                "[url \"file://{}\"]\n\tinsteadOf = {GITLAB_REMOTE}\n",
                fixture.upstream.display()
            ),
        )
        .unwrap();
        succeeded(
            fixture
                .command(env!("CARGO_BIN_EXE_jx"))
                .args(["clone", "work:platform/backend/api"])
                .output()
                .unwrap(),
        );
        fixture
    }

    fn config_home(&self) -> PathBuf {
        self.home.path().join(".config")
    }

    fn sync(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_jx"))
            .current_dir(&self.checkout)
            .env("GIT_TRACE", self.home.path().join("git.trace"))
            .arg("sync")
            .args(args)
            .output()
            .unwrap()
    }

    fn jj(&self, args: &[&str]) -> Output {
        self.command("jj")
            .current_dir(&self.checkout)
            .args(args)
            .output()
            .unwrap()
    }

    fn git(&self, args: &[&str]) -> String {
        succeeded(
            self.command("git")
                .current_dir(&self.upstream)
                .args(args)
                .output()
                .unwrap(),
        )
    }

    fn commit_upstream(&self, path: &str, contents: &str) -> String {
        fs::write(self.upstream.join(path), contents).unwrap();
        self.git(&["add", path]);
        self.git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            path,
        ]);
        self.git(&["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn rev(&self, revset: &str, template: &str) -> String {
        succeeded(self.jj(&["log", "--no-graph", "-r", revset, "-T", template]))
    }

    fn assert_no_push(&self) {
        let trace = fs::read_to_string(self.home.path().join("git.trace")).unwrap();
        assert!(trace.contains("git fetch"), "{trace}");
        assert!(!trace.contains("git push"), "{trace}");
    }

    fn command(&self, program: &str) -> Command {
        let home = self.home.path();
        let mut command = Command::new(program);
        command
            .current_dir(home)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", self.config_home())
            .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("JJ_USER", "Test")
            .env("JJ_EMAIL", "test@example.test")
            .env_remove("JX_GITHUB_TOKEN")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env_remove("GITLAB_TOKEN")
            .env_remove("JX_GITLAB_HOST")
            .env_remove("JX_GITLAB_TOKEN");
        command
    }
}

fn succeeded(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}
