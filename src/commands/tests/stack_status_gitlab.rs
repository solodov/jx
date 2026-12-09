use super::*;
use crate::{
    domain::GitLabStackStatusRow,
    gitlab::{GitLabApproval, GitLabApprovals, GitLabUser},
};

#[test]
fn stack_status_reads_gitlab_metadata_for_current_and_global_views() {
    let workspace = TestWorkspace::new_under("gitlab-work/platform/service");
    workspace.write_home_file(".config/jx/config.toml", GITLAB_LAYOUT_CONFIG);
    workspace.write_git_config(
        "[remote \"origin\"]\n    url = git@gitlab.com:example/platform/service.git\n",
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let services = FakeServices {
        gitlab_stack_status_report: Some(report()),
        ..FakeServices::default()
    };

    for args in [
        ["jx", "stack", "status", "-a"].as_slice(),
        ["jx", "stack", "status"].as_slice(),
    ] {
        let result =
            run_with_args_and_services(args.iter().copied(), &environment, &services).unwrap();
        assert_eq!(result.exit_code, 0);
        assert!(result
            .stdout
            .contains("https://gitlab.com/example/platform/service/-/merge_requests/9"));
        assert!(result.stdout.contains("Chk Rev Lag  Title"));
        assert!(result.stdout.contains("✓   ✓"));
        assert!(!result.stdout.contains("topic → main"));
        assert!(result
            .stdout
            .lines()
            .any(|line| line.ends_with("Pat, Alice")));
        assert!(!result.stdout.contains("alice-login"));
        assert!(!result.stdout.contains("requires a GitHub origin"));
    }
    assert_eq!(
        *services.gitlab_stack_status_requests.borrow(),
        ["example/platform/service", "example/platform/service"]
    );
}

#[test]
fn stack_status_json_identifies_gitlab_without_github_pull_request_fields() {
    let entry = GlobalStackStatusEntry::gitlab(
        Some("service".to_owned()),
        "/workspace/service".into(),
        "~/service".to_owned(),
        Ok(report()),
    );
    let output = render_stack_status_json(&[entry]);
    let json: serde_json::Value = serde_json::from_str(&output).unwrap();
    let repo = &json["repositories"][0];
    assert_eq!(repo["provider"], "gitlab");
    assert_eq!(repo["repository"], "example/platform/service");
    assert!(repo.get("pullRequests").is_none());
    let mr = &repo["mergeRequests"][0];
    assert_eq!(mr["iid"], 9);
    assert_eq!(mr["branch"], "topic");
    assert_eq!(mr["targetBranch"], "main");
    assert_eq!(mr["pipelineStatus"], "success");
    assert_eq!(mr["approvals"]["approved"], true);
    assert!(mr["approvals"].get("approvedBy").is_none());
    assert!(mr.get("reviewers").is_none());
}

#[test]
fn global_stack_status_preserves_github_rows_alongside_gitlab() {
    let gitlab = GlobalStackStatusEntry::gitlab(
        Some("service".to_owned()),
        "/workspace/service".into(),
        "~/service".to_owned(),
        Ok(report()),
    );
    let github = GlobalStackStatusEntry {
        key: Some("github-checkout".to_owned()),
        root: "/workspace/github-checkout".into(),
        display_root: "~/github-checkout".to_owned(),
        repository: Some(GitHubRepository {
            owner: "example".to_owned(),
            name: "github-checkout".to_owned(),
        }),
        result: Err("existing GitHub error".to_owned()),
        local_aliases: BTreeMap::new(),
    };
    let frame = render_global_stack_status(
        &[github, gitlab],
        2,
        Path::new("/workspace"),
        false,
        None,
        PullRequestTableLayout::Flow,
        &BTreeMap::new(),
    );

    assert!(frame
        .text
        .contains("https://github.com/example/github-checkout"));
    assert!(frame.text.contains("existing GitHub error"));
    assert!(frame
        .text
        .contains("https://gitlab.com/example/platform/service/-/merge_requests/9"));
}

fn report() -> GitLabStackStatusReport {
    GitLabStackStatusReport {
        project: "example/platform/service".to_owned(),
        url: "https://gitlab.com/example/platform/service".to_owned(),
        rows: vec![GitLabStackStatusRow {
            iid: 9,
            title: "Fix service".to_owned(),
            branch: "topic".to_owned(),
            target_branch: "main".to_owned(),
            url: "https://gitlab.com/example/platform/service/-/merge_requests/9".to_owned(),
            depth: 0,
            lifecycle: "open",
            pipeline_status: Some("success".to_owned()),
            approvals: Some(GitLabApprovals {
                approved: Some(true),
                approvals_required: Some(1),
                approvals_left: Some(0),
                approved_by: vec![GitLabApproval {
                    user: GitLabUser {
                        username: "alice-login".to_owned(),
                        name: Some("Alice Reviewer".to_owned()),
                    },
                }],
            }),
            reviewers: vec![
                GitLabUser {
                    username: "pat-login".to_owned(),
                    name: Some("Pat Reviewer".to_owned()),
                },
                GitLabUser {
                    username: "alice-login".to_owned(),
                    name: Some("Alice Reviewer".to_owned()),
                },
            ],
            merge_status: Some("mergeable".to_owned()),
        }],
    }
}
