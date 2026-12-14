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
fn gitlab_review_adds_unclaimed_rows_only_for_projects_that_opt_in() {
    let workspace = TestWorkspace::new();
    configure_unassigned_reviews(&workspace, true);
    let environment = environment(&workspace, "review-token", false);
    let mut inbox = gitlab_inbox();
    let mut open = unclaimed_review(&inbox);
    open.status.number = 13;
    let mut other = open.clone();
    other.repository.slug = "example/outside".to_owned();
    other.status.title = "Outside the queue".to_owned();
    inbox.requests.extend([open, other]);
    let services = FakeServices {
        gitlab_review: Some(inbox),
        ..Default::default()
    };
    let live = run_with_args_and_services(["jx", "review"], &environment, &services).unwrap();
    assert!(live.stdout.contains("Incoming MR"));
    let waiting = live
        .stdout
        .lines()
        .find(|line| line.contains("Waiting MR"))
        .unwrap();
    assert!(waiting.contains(" Unc "));
    assert!(waiting.contains("backend"));
    assert!(waiting.ends_with("GitLab"));
    assert!(!waiting.contains("unclaimed"));
    assert!(!live.stdout.contains("Outside the queue"));
    assert_eq!(
        services.gitlab_unassigned_project_calls.borrow().as_slice(),
        &[vec!["example/subgroup/service".to_owned()]]
    );

    let cached = run_with_args_and_services(
        ["jx", "review", "--cached", "--format", "json-v2"],
        &environment,
        &services,
    )
    .unwrap();
    let data: serde_json::Value = serde_json::from_str(&cached.stdout).unwrap();
    let rows = data["pullRequests"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let unclaimed = rows.iter().find(|row| row["number"] == 13).unwrap();
    assert_eq!(unclaimed["viewerReviewSignal"], "unclaimed");
    assert!(unclaimed.get("requestedUsers").is_none());
    assert_eq!(services.gitlab_review_calls.get(), 1);

    configure_unassigned_reviews(&workspace, false);
    let disabled =
        run_with_args_and_services(["jx", "review", "--cached"], &environment, &services).unwrap();
    assert!(disabled.stdout.contains("Incoming MR"));
    assert!(!disabled.stdout.contains("Waiting MR"));
}

#[test]
fn an_older_unclaimed_mr_uses_the_pickup_target_independently_of_assigned_wait() {
    let workspace = TestWorkspace::new();
    configure_unassigned_reviews(&workspace, true);
    let environment = environment(&workspace, "review-token", false);
    let mut inbox = gitlab_inbox();
    let mut open = unclaimed_review(&inbox);
    open.status.number = 13;
    let old = (chrono::Utc::now() - chrono::TimeDelta::hours(5)).to_rfc3339();
    open.status.created_at = Some(old.clone());
    inbox.requests[0].requested_at = Some(old);
    inbox.requests.push(open);
    let services = FakeServices {
        gitlab_review: Some(inbox),
        ..Default::default()
    };
    let live = run_with_args_and_services(["jx", "review"], &environment, &services).unwrap();
    let waiting = live
        .stdout
        .lines()
        .find(|line| line.contains("Waiting MR"))
        .unwrap();
    let assigned = live
        .stdout
        .lines()
        .find(|line| line.contains("Incoming MR"))
        .unwrap();
    assert!(waiting.contains(" Un! "));
    assert!(!assigned.contains("Un!"));
    assert!(!assigned.contains("Unc"));
}

#[test]
fn dismissed_unclaimed_gitlab_review_returns_when_it_is_assigned_to_me() {
    let workspace = TestWorkspace::new();
    configure_unassigned_reviews(&workspace, true);
    let environment = environment(&workspace, "review-token", false);
    let mut inbox = gitlab_inbox();
    inbox.requests[0] = unclaimed_review(&inbox);
    let mut services = FakeServices {
        gitlab_review: Some(inbox),
        ..Default::default()
    };
    let result =
        run_with_args_and_services(["jx", "review", "dismiss", "!12"], &environment, &services)
            .unwrap();
    assert!(result.stdout.contains("change in reviewer assignment"));
    let hidden =
        run_with_args_and_services(["jx", "review", "--cached"], &environment, &services).unwrap();
    assert!(!hidden.stdout.contains("Waiting MR"));

    // GitLab's assignment timestamp may be absent, but it is no longer unclaimed.
    let request = &mut services.gitlab_review.as_mut().unwrap().requests[0];
    request.unclaimed = false;
    request.status.requested_reviewers =
        ReviewerSelection::new(["gitlab-reviewer"], std::iter::empty::<&str>());
    request.status.review_status = PullRequestReviewStatus::ReviewRequested;
    let refreshed = run_with_args_and_services(["jx", "review"], &environment, &services).unwrap();
    assert!(refreshed.stdout.contains("Waiting MR"));
    assert!(!refreshed.stdout.contains(" Unc "));
    assert!(!refreshed.stdout.contains(" Un! "));
}

fn configure_unassigned_reviews(workspace: &TestWorkspace, enabled: bool) {
    workspace.write_home_file(".config/jx/config.toml", &format!(
        "[[repo.rules]]\nrepo = 'example/subgroup/service'\n[repo.rules.review]\ninclude_unassigned = {enabled}\n"
    ));
}

fn unclaimed_review(inbox: &GitLabReviewInbox) -> GitLabIncomingReview {
    let mut request = inbox.requests[0].clone();
    request.status.title = "Waiting MR".to_owned();
    request.status.requested_reviewers = ReviewerSelection::default();
    request.status.review_status = PullRequestReviewStatus::NotReviewed;
    request.requested_at = None;
    request.unclaimed = true;
    request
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
    assert_eq!(rows[1]["checkStatus"], "failing");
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
fn gitlab_inbox_requires_a_matching_origin_before_enabling_checkout_actions() {
    let workspace = TestWorkspace::new();
    workspace.write_home_file(
        ".config/jx/config.toml",
        r#"
[[layout.sources]]
name = "gitlab"
provider = "gitlab"
host = "gitlab.com"
clone_url = "ssh"

[[layout.rules]]
source = "gitlab"
owner = "example"
root = "~/gitlab"
path = "{repo}"
"#,
    );
    let root = workspace.create_jj_workspace("gitlab/subgroup/service");
    let environment = environment(&workspace, "review-token", false);
    let services = FakeServices {
        gitlab_review: Some(gitlab_inbox()),
        ..Default::default()
    };
    TestWorkspace::write_git_config_at(
        &root,
        "[remote \"origin\"]\n    url = git@gitlab.com:example/subgroup/service.git\n",
    );
    for external in [false, true] {
        if external {
            JjWorkspace::load(root.clone())
                .unwrap()
                .set_git_remote_url("origin", "git@gitlab.com:fork/subgroup/service.git")
                .unwrap();
        }
        let result = run_with_args_and_services(
            ["jx", "review", "--format", "json-v2"],
            &environment,
            &services,
        )
        .unwrap();
        let output: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
        let row = &output["pullRequests"][0];
        assert_eq!(row["external"], external);
        assert_eq!(
            row["root"].as_str(),
            (!external).then(|| root.to_str().unwrap())
        );
    }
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

#[test]
fn a_failed_github_refresh_leaves_the_gitlab_inbox_visible() {
    let workspace = TestWorkspace::new();
    let environment = environment(&workspace, "review-token", true);
    let mut services = mixed_services();
    services.review_requests_auth_failed = true;
    let result = run_with_args_and_services(
        ["jx", "review", "--format", "json-v2"],
        &environment,
        &services,
    )
    .unwrap();
    let output: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    assert!(output["hostErrors"]["github.com"]
        .as_str()
        .unwrap()
        .contains("Bad credentials"));
    assert!(output["viewers"].get("github.com").is_none());
    assert_eq!(output["pullRequests"][0]["title"], "Incoming MR");
    assert_eq!(services.gitlab_review_calls.get(), 1);
}

#[test]
fn gitlab_dismissal_is_local_and_scoped_to_the_project_and_reviewer() {
    let workspace = TestWorkspace::new();
    let first_env = environment(&workspace, "review-token-a", false);
    let second_env = environment(&workspace, "review-token-b", false);
    let mut inbox = gitlab_inbox();
    let main = inbox.requests[0].clone();
    let mut other = main.clone();
    other.repository.slug = "example/other-service".to_owned();
    other.status.title = "Same number elsewhere".to_owned();
    inbox.requests.push(other);
    let mut services = FakeServices {
        gitlab_review: Some(inbox.clone()),
        ..Default::default()
    };
    let run = |args: &[&str], env: &RuntimeEnvironment, svc: &FakeServices| {
        run_with_args_and_services(args.iter().copied(), env, svc)
    };

    run(&["jx", "review"], &first_env, &services).unwrap();
    let ambiguous = run(
        &["jx", "review", "--cached", "dismiss", "!12"],
        &first_env,
        &services,
    )
    .unwrap_err();
    assert!(ambiguous.to_string().contains("ambiguous"));
    let url = main.repository.request_url(main.status.number);
    let result = run(
        &["jx", "review", "--cached", "dismiss", &url],
        &first_env,
        &services,
    )
    .unwrap();
    assert!(result.stdout.contains("Dismissed "));
    let result = run(&["jx", "review", "--cached"], &first_env, &services).unwrap();
    assert!(!result.stdout.contains("Incoming MR"));
    assert!(result.stdout.contains("Same number elsewhere"));
    let result = run(
        &["jx", "review", "--cached", "dismissed"],
        &first_env,
        &services,
    )
    .unwrap();
    assert!(result.stdout.contains("Incoming MR"));
    assert!(!result.stdout.contains("Same number elsewhere"));
    assert_eq!(services.gitlab_review_calls.get(), 1);

    let mut other_account = inbox.clone();
    other_account.viewer.id += 1;
    services.gitlab_review = Some(other_account);
    let result = run(&["jx", "review"], &second_env, &services).unwrap();
    assert!(result.stdout.contains("Incoming MR"));
    assert_eq!(services.review_request_calls.get(), 0);
    let restored = run(
        &["jx", "review", "undismiss", "example/subgroup/service!12"],
        &first_env,
        &services,
    )
    .unwrap();
    assert!(restored.stdout.contains("Undismissed "));
    assert_eq!(services.gitlab_review_calls.get(), 2);
    let result = run(&["jx", "review", "--cached"], &first_env, &services).unwrap();
    assert!(result.stdout.contains("Incoming MR"));
}

#[test]
fn fresh_gitlab_reviews_return_after_new_commits_or_an_observed_absence() {
    let workspace = TestWorkspace::new();
    let environment = environment(&workspace, "review-token-a", false);
    let original = gitlab_inbox();
    let mut services = FakeServices {
        gitlab_review: Some(original.clone()),
        ..Default::default()
    };
    let show = |svc: &FakeServices| {
        run_with_args_and_services(["jx", "review"], &environment, svc)
            .unwrap()
            .stdout
    };
    let dismiss = |svc: &FakeServices| {
        run_with_args_and_services(
            ["jx", "review", "--cached", "dismiss", "!12"],
            &environment,
            svc,
        )
        .unwrap();
    };
    assert!(show(&services).contains("Incoming MR"));
    dismiss(&services);
    let mut changed = original.clone();
    changed.requests[0].status.latest_commit_oid = Some("newer-head".to_owned());
    services.gitlab_review = Some(changed);
    assert!(show(&services).contains("Incoming MR"));
    services.gitlab_review = Some(original.clone());
    assert!(show(&services).contains("Incoming MR"));
    dismiss(&services);

    services.gitlab_review.as_mut().unwrap().requests.clear();
    assert!(!show(&services).contains("Incoming MR"));
    services.gitlab_review = Some(original);
    assert!(show(&services).contains("Incoming MR"));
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
    status.check_status = PullRequestCheckStatus::Failing;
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
            unclaimed: false,
        }],
    }
}
