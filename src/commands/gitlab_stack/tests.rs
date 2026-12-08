use super::*;
use crate::gitlab::test_support::{mr, project, viewer, Server};
use crate::repository::LayoutProvider;
use serde_json::json;
use std::fs;

#[test]
fn publishes_parent_first_and_resyncs_the_same_merge_requests() {
    let temp = tempfile::tempdir().unwrap();
    let upstream = temp.path().join("upstream");
    let checkout = temp.path().join("checkout");
    fs::create_dir(&upstream).unwrap();
    run("git", &upstream, &["init", "--initial-branch=main"]);
    let origin = format!("file://{}", upstream.display());
    commit(&upstream, "trunk.txt", "base\n");
    run_jj_git_clone(temp.path(), &origin, &checkout).unwrap();
    let environment = RuntimeEnvironment::new(
        &checkout,
        [("HOME".to_owned(), temp.path().display().to_string())],
    );
    let services = ProductionServices::new(&environment).unwrap();
    let context = LocalRepositoryContext::discover(&environment).unwrap();
    let origin = context
        .remotes
        .iter()
        .find(|remote| remote.name == "origin")
        .unwrap()
        .configured_url
        .clone();
    let repository = ForgeRepository {
        instance: crate::repository::ForgeInstance {
            provider: LayoutProvider::GitLab,
            host: "gitlab.company.test".to_owned(),
        },
        namespace: "platform/backend".to_owned(),
        name: "api".to_owned(),
    };
    run("jj", &checkout, &["describe", "-m", "Root"]);
    fs::write(checkout.join("root.txt"), "root\n").unwrap();
    let root = format!("jx/{}", rev(&checkout, "@", "change_id"));
    run("jj", &checkout, &["new", "-m", "Child"]);
    fs::write(checkout.join("child.txt"), "child\n").unwrap();
    let child = format!("jx/{}", rev(&checkout, "@", "change_id"));
    let request = StackPublishRequest {
        revisions: Vec::new(),
        yes: true,
        task_id: None,
        no_task_id: false,
        labels: Vec::new(),
        reviewers: Vec::new(),
        fixes: Vec::new(),
        fixes_attached: false,
        ready: Vec::new(),
        draft: Vec::new(),
        apply_to_stack: true,
        no_event_handlers: false,
    };
    let root_mr = mr(11, &root, "main");
    let child_mr = mr(12, &child, &root);
    let publish = |responses| {
        let server = Server::json(responses);
        let client = GitLabClient::for_test(server.address);
        let result = super::publish::publish_with_client(
            &context,
            &origin,
            &request,
            &services,
            &SilentProgress,
            &repository,
            &client,
        )
        .unwrap();
        assert!(result.stdout.contains(&format!("{root} → main  https://gitlab.company.test/platform/backend/api/-/merge_requests/11")), "{}", result.stdout);
        assert!(result.stdout.contains(&format!("{child} → {root}  https://gitlab.company.test/platform/backend/api/-/merge_requests/12")), "{}", result.stdout);
        server.finish()
    };
    let first = publish(vec![
        project(),
        viewer(),
        json!([]),
        json!([]),
        root_mr.clone(),
        child_mr.clone(),
    ]);
    assert!(
        first[4].starts_with("POST ") && first[4].contains("target_branch=main"),
        "{}",
        first[4]
    );
    assert!(
        first[5].starts_with("POST ")
            && first[5].contains(&format!("target_branch={}", root.replace('/', "%2F"))),
        "{}",
        first[5]
    );
    let second = publish(vec![project(), viewer(), root_mr.clone(), child_mr.clone()]);
    assert!(second.iter().all(|request| request.starts_with("GET ")));

    let old_root = git_ref(&upstream, &root);
    let old_child = git_ref(&upstream, &child);
    commit(&upstream, "other.txt", "trunk advance\n");
    let outcome = JjWorkspace::load(&checkout)
        .unwrap()
        .fetch_origin()
        .unwrap();
    assert!(!outcome.rebased_commits.is_empty());

    let resync = |responses| {
        let server = Server::json(responses);
        let result = resync_with(
            &context,
            &repository,
            &origin,
            "main",
            &services,
            &SilentProgress,
            || Ok(GitLabClient::for_test(server.address)),
        );
        let requests = server.finish();
        assert!(requests.iter().all(|request| request.starts_with("GET ")));
        result
    };
    // Branch iteration is alphabetical, not stack order; answer each lookup accordingly.
    let wrong_target = mr(12, &child, "main");
    let wrong = if root < child {
        vec![project(), root_mr.clone(), wrong_target]
    } else {
        vec![project(), wrong_target]
    };
    let error = resync(wrong).unwrap_err();
    assert!(error.to_string().contains("does not target"), "{error}");
    assert_eq!(git_ref(&upstream, &root), old_root);
    assert_eq!(git_ref(&upstream, &child), old_child);

    let valid = if root < child {
        vec![project(), root_mr, child_mr]
    } else {
        vec![project(), child_mr, root_mr]
    };
    assert_eq!(resync(valid).unwrap(), 2);
    let new_root = git_ref(&upstream, &root);
    let new_child = git_ref(&upstream, &child);
    assert_ne!(new_root, old_root);
    assert_ne!(new_child, old_child);
    assert_eq!(git_ref(&upstream, &format!("{child}^")), new_root);
    assert_eq!(
        git_ref(&upstream, &format!("{root}^")),
        git_ref(&upstream, "main")
    );
    let file = GitLabStackFile::open(&context.repository_root, false)
        .unwrap()
        .unwrap();
    let saved = file.read().unwrap().unwrap();
    assert_eq!(saved.branches[&root].iid, 11);
    assert_eq!(saved.branches[&child].iid, 12);
    assert_eq!(saved.branches[&child].target_branch, root);
    assert!(!context.repository_root.join(".jx/stack.toml").exists());
    drop(file);
    assert_eq!(
        resync_with(
            &context,
            &repository,
            &origin,
            "main",
            &services,
            &SilentProgress,
            || panic!("no need for API access without a pending push")
        )
        .unwrap(),
        0
    );
}

fn commit(root: &Path, file: &str, text: &str) {
    fs::write(root.join(file), text).unwrap();
    run("git", root, &["add", file]);
    run(
        "git",
        root,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            file,
        ],
    );
}

fn rev(root: &Path, revision: &str, template: &str) -> String {
    run(
        "jj",
        root,
        &["log", "--no-graph", "-r", revision, "-T", template],
    )
}

fn git_ref(root: &Path, reference: &str) -> String {
    run("git", root, &["rev-parse", reference])
}

fn run(tool: &str, root: &Path, arguments: &[&str]) -> String {
    let output = ProcessCommand::new(tool)
        .current_dir(root)
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{tool} {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}
