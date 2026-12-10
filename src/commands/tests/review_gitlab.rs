use super::*;
use crate::gitlab::{GitLabIncomingReview, GitLabReviewInbox, GitLabReviewViewer};

#[test]
fn gitlab_review_uses_only_its_own_credential_and_cache() {
    let workspace = TestWorkspace::new();
    let environment = environment(&workspace, "review-token-a", false);
    let services = FakeServices {
        gitlab_review: Some(gitlab_inbox()),
        ..Default::default()
    };
    let live = run_with_args_and_services(["jx", "review"], &environment, &services).unwrap();
    assert!(live
        .stdout
        .contains("example/subgroup/service (gitlab.com)"));
    assert!(live.stdout.contains("Incoming MR"));
    assert_eq!(services.review_request_calls.get(), 0);
    assert_eq!(services.gitlab_review_calls.get(), 1);

    let offline = FakeServices::default();
    let result =
        run_with_args_and_services(["jx", "review", "--cached"], &environment, &offline).unwrap();
    assert_eq!(result.stdout, live.stdout);
    assert_eq!(offline.gitlab_review_calls.get(), 0);
    let changed_token = self::environment(&workspace, "review-token-b", false);
    let error = run_with_args_and_services(["jx", "review", "--cached"], &changed_token, &offline)
        .unwrap_err();
    assert!(error.to_string().contains("no cached GitLab review inbox"));
    assert_eq!(offline.gitlab_review_calls.get(), 0);

    let stale = run_with_args_and_services(["jx", "review"], &environment, &offline).unwrap();
    assert!(stale.stdout.contains("Showing cached results."));
    assert!(stale.stdout.contains("Incoming MR"));
}

#[test]
fn mixed_inbox_keeps_hosts_distinct_in_json_and_in_dashboard_targets() {
    let workspace = TestWorkspace::new();
    let environment = environment(&workspace, "review-token", true);
    let services = mixed_services();
    let result = run_with_args_and_services(
        ["jx", "review", "--format", "json-v2"],
        &environment,
        &services,
    )
    .unwrap();
    let output: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    assert_eq!(output["version"], 2);
    assert_eq!(output["viewers"]["github.com"]["login"], "github-reviewer");
    assert_eq!(output["viewers"]["gitlab.com"]["login"], "gitlab-reviewer");
    let rows = output["pullRequests"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["number"], rows[1]["number"]);
    assert_eq!(rows[0]["host"], "github.com");
    assert_eq!(rows[1]["host"], "gitlab.com");
    assert_eq!(rows[1]["repository"], "example/subgroup/service");
    assert_eq!(
        rows[1]["url"],
        "https://gitlab.com/example/subgroup/service/-/merge_requests/12"
    );

    let json_v1 = run_with_args_and_services(
        ["jx", "review", "--format", "json"],
        &environment,
        &services,
    )
    .unwrap();
    let old: serde_json::Value = serde_json::from_str(&json_v1.stdout).unwrap();
    assert_eq!(old["version"], 1);
    assert_eq!(old["pullRequests"].as_array().unwrap().len(), 1);
    assert_eq!(services.gitlab_review_calls.get(), 1);

    let frame = load_review_dashboard_snapshot(
        ReviewRequest {
            action: ReviewAction::Show,
            repo_filters: vec!["gitlab.com/example/*".to_owned()],
            interactive: true,
            refresh_seconds: 30,
            format: ReviewFormat::Human,
            cached: true,
        },
        &environment,
        &services,
        ReviewCleanupMode::ReadOnly,
    )
    .unwrap();
    let frame = frame
        .render(DashboardRenderOptions {
            color: false,
            terminal_width: Some(120),
        })
        .unwrap();
    assert_eq!(frame.rows.len(), 1);
    let target = &frame.rows[0].target;
    assert_eq!(target.repository.host, "gitlab.com");
    assert_eq!(
        target.pr_url,
        "https://gitlab.com/example/subgroup/service/-/merge_requests/12"
    );
    assert_eq!(target.head_oid.as_deref(), Some("fixture-head"));
}

#[test]
fn a_failed_gitlab_refresh_leaves_the_github_inbox_visible() {
    let workspace = TestWorkspace::new();
    let environment = environment(&workspace, "expired-token", true);
    let mut services = mixed_services();
    services.gitlab_review = None;
    let result = run_with_args_and_services(["jx", "review"], &environment, &services).unwrap();
    assert!(result
        .stdout
        .contains("gitlab.com: GitLab.com denied access"));
    assert!(result.stdout.contains("Incoming PR"));
    assert!(!result.stdout.contains("Showing cached results."));
}

fn environment(workspace: &TestWorkspace, gitlab_token: &str, github: bool) -> RuntimeEnvironment {
    RuntimeEnvironment::new(
        workspace.path(),
        workspace
            .home_environment()
            .into_iter()
            .chain([("JX_GITLAB_TOKEN".to_owned(), gitlab_token.to_owned())])
            .chain(github.then(|| ("GH_TOKEN".to_owned(), "placeholder-token".to_owned()))),
    )
}

fn mixed_services() -> FakeServices {
    FakeServices {
        github_login: "github-reviewer".to_owned(),
        review_requests: vec![review_request("example", "service", 12)],
        pull_requests_with_history: BTreeMap::from([(
            12,
            PullRequestWithHistory {
                status: review_status_record(12, "Incoming PR", "github-author", false),
                actions: Vec::new(),
                history: Vec::new(),
            },
        )]),
        gitlab_review: Some(gitlab_inbox()),
        ..Default::default()
    }
}

fn gitlab_inbox() -> GitLabReviewInbox {
    let mut status = review_status_record(12, "Incoming MR", "gitlab-author", false);
    status.url = None;
    status.latest_commit_oid = Some("fixture-head".to_owned());
    GitLabReviewInbox {
        viewer: GitLabReviewViewer {
            id: 8,
            username: "gitlab-reviewer".to_owned(),
            name: Some("GitLab Reviewer".to_owned()),
        },
        requests: vec![GitLabIncomingReview {
            repository: RequestRepository {
                host: "gitlab.com".to_owned(),
                slug: "example/subgroup/service".to_owned(),
            },
            status,
            author_name: Some("GitLab Author".to_owned()),
            requested_at: Some("2026-06-01T12:04:00Z".to_owned()),
        }],
    }
}
