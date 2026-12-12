use super::*;

#[test]
fn everyone_applies_existing_repo_globs_and_reports_both_providers() {
    let workspace = TestWorkspace::new_uninitialized_under("");
    workspace.write_home_file(".config/jx/config.toml", GITLAB_LAYOUT_CONFIG);
    let github = workspace.create_jj_workspace("src/github.com/other/api-core");
    let gitlab = workspace.create_jj_workspace("gitlab-work/platform/api-service");
    let excluded = workspace.create_jj_workspace("gitlab-work/platform/frontend");
    for (root, url) in [
        (&github, "git@github.com:other/api-core.git"),
        (&gitlab, "git@gitlab.com:example/platform/api-service.git"),
        (&excluded, "git@gitlab.com:example/platform/frontend.git"),
    ] {
        TestWorkspace::write_git_config_at(root, &format!("[remote \"origin\"]\nurl = {url}\n"));
    }
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let services = FakeServices {
        open_stack_reports: BTreeMap::from([
            (github.clone(), report("github", "other/api-core", "alice")),
            (
                gitlab.clone(),
                report("gitlab", "example/platform/api-service", "bob"),
            ),
        ]),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        [
            "jx",
            "stack",
            "status",
            "-a",
            "--everyone",
            "api-*",
            "--format",
            "json",
        ],
        &environment,
        &services,
    )
    .unwrap();

    let data: serde_json::Value = serde_json::from_str(&result.stdout).unwrap();
    let entries = data["repositories"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        let requests = entry["requests"].as_array().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["depth"], 0);
        assert!(requests[0]["parent"].is_null());
    }
    let rows = entries
        .iter()
        .map(|entry| {
            (
                entry["provider"].as_str().unwrap(),
                entry["requests"][0]["author"].as_str().unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        rows,
        BTreeMap::from([("github", "alice"), ("gitlab", "bob")])
    );
    let roots = services.open_stack_roots.borrow();
    assert_eq!(roots.len(), 2);
    assert!(roots.contains(&github) && roots.contains(&gitlab));
    assert!(!excluded.join(".jx/stack.toml").exists());
    assert!(!github.join(".jx/stack.toml").exists());
    assert!(!gitlab.join(".jx/stack.toml").exists());
}

#[test]
fn everyone_does_not_load_or_update_the_personal_stack_file() {
    let workspace = TestWorkspace::new();
    workspace.write_git_config("[remote \"origin\"]\nurl = git@gitlab.com:example/service.git\n");
    let malformed_metadata = "not valid toml !\n";
    workspace.write_file(".jx/stack.toml", malformed_metadata);
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        open_stack_reports: BTreeMap::from([(
            workspace.path(),
            report("gitlab", "example/service", "bob"),
        )]),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        ["jx", "stack", "status", "--everyone"],
        &environment,
        &services,
    )
    .unwrap();

    assert!(result.stdout.contains(" Bob        ✓"));
    assert!(result.stdout.contains("/-/merge_requests/9"));
    assert_eq!(
        fs::read_to_string(workspace.path().join(".jx/stack.toml")).unwrap(),
        malformed_metadata
    );
    assert!(services.gitlab_stack_status_requests.borrow().is_empty());
}

#[test]
fn github_everyone_uses_display_names_without_changing_json_authors() {
    let workspace = TestWorkspace::new();
    workspace.write_git_config("[remote \"origin\"]\nurl = git@github.com:example/service.git\n");
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        open_stack_reports: BTreeMap::from([(
            workspace.path(),
            report("github", "example/service", "alice-login"),
        )]),
        github_user_display_names: BTreeMap::from([(
            "alice-login".to_owned(),
            "Alice Reviewer".to_owned(),
        )]),
        ..FakeServices::default()
    };
    let human = run_with_args_and_services(
        ["jx", "stack", "status", "--everyone"],
        &environment,
        &services,
    )
    .unwrap();
    assert!(human.stdout.contains(" Alice      ✓"));
    assert!(!human.stdout.contains("alice-login"));
    let json = run_with_args_and_services(
        ["jx", "stack", "status", "--everyone", "--format", "json"],
        &environment,
        &services,
    )
    .unwrap();
    assert!(json.stdout.contains("\"author\": \"alice-login\""));
    assert_eq!(services.github_user_display_name_calls.get(), 1);
}

#[test]
fn both_providers_emit_selectable_open_requests_with_shared_status_cells() {
    let entries = [
        GlobalStackStatusEntry::current(
            "/github".into(),
            report("github", "example/service", "alice"),
        ),
        GlobalStackStatusEntry::current(
            "/gitlab".into(),
            report("gitlab", "example/service", "bob"),
        ),
    ];
    let frame = render_stack_status(
        &entries,
        false,
        Some(90),
        PullRequestTableLayout::FitTerminal,
        &BTreeMap::from([
            ("alice".to_owned(), "Alice Reviewer".to_owned()),
            ("bob".to_owned(), "Wrong Provider".to_owned()),
        ]),
    );
    assert_eq!(frame.rows.len(), 2);
    for (row, author) in frame.rows.iter().zip(["Alice", "Bob"]) {
        let line = frame.text.lines().nth(row.line).unwrap();
        assert!(line.contains(&osc8_link(&row.target.pr_url, "9")));
        assert!(line.contains("✓   ✓"));
        assert!(line.contains(&format!(" {author:<10} ✓")), "{line:?}");
        assert!(!line.contains("topic → main"));
        assert_eq!(row.target.branch, "topic");
        assert_eq!(row.target.base_branch, "main");
    }
}

#[test]
fn from_column_truncates_long_logins_and_preserves_blank_cells() {
    let mut github = report("github", "example/service", "longauthorlogin");
    let mut gitlab = report("gitlab", "example/service", "bob");
    gitlab.rows[0].value.author = None;
    github.rows[0].value.reviewers = vec![StackReviewer {
        person: StackPerson {
            login: "reviewer".to_owned(),
            display_name: None,
        },
        state: ReviewerTokenState::Approved,
    }];
    let entries = [
        GlobalStackStatusEntry::current("/github".into(), github),
        GlobalStackStatusEntry::current("/gitlab".into(), gitlab),
    ];
    let frame = render_stack_status(
        &entries,
        false,
        None,
        PullRequestTableLayout::Flow,
        &BTreeMap::new(),
    );
    let cell_and_status = |row: &RenderedRequestRow| {
        frame
            .text
            .lines()
            .nth(row.line)
            .unwrap()
            .split_once(&osc8_link(&row.target.pr_url, "9"))
            .unwrap()
            .1
    };
    assert!(cell_and_status(&frame.rows[0]).starts_with("       longautho… ✓"));
    assert!(cell_and_status(&frame.rows[0]).ends_with("  reviewer"));
    assert!(cell_and_status(&frame.rows[1]).starts_with("                  ✓"));
    assert!(!frame.text.contains("longauthorlogin"));
}

fn report(provider: &str, repository: &str, author: &str) -> StackStatusReport {
    let (kind, host, path) = if provider == "github" {
        (RequestKind::Pull, "github.com", "pull")
    } else {
        (RequestKind::Merge, "gitlab.com", "-/merge_requests")
    };
    let url = format!("https://{host}/{repository}");
    let row = StackStatusRow {
        title: "Example".to_owned(),
        branch: "topic".to_owned(),
        lifecycle: RequestLifecycle::Open,
        check: Some(PullRequestCheckStatus::Passing),
        review: Some(RequestReviewState::Approved),
        parent_branch: Some("main".to_owned()),
        author: Some(StackPerson {
            login: author.to_owned(),
            display_name: (kind == RequestKind::Merge).then(|| "Bob Reviewer".to_owned()),
        }),
        request: Some(StackRequestLink {
            number: 9,
            url: format!("{url}/{path}/9"),
            target_branch: "main".to_owned(),
            source_branch: "topic".to_owned(),
            same_repository: true,
            head_oid: None,
            source_statuses: OpenRequestStatusLabels {
                check: Some("success".to_owned()),
                review: Some("approved".to_owned()),
                merge: None,
            },
        }),
        ..StackStatusRow::default()
    };
    let mut draft = row.clone();
    draft.lifecycle = RequestLifecycle::Draft;
    draft.title = "Filtered draft".to_owned();
    draft.branch = "main".to_owned();
    draft.parent_branch = None;
    let draft_request = draft.request.as_mut().unwrap();
    draft_request.number = 8;
    draft_request.url = format!("{url}/{path}/8");
    let mut closed = draft.clone();
    closed.lifecycle = RequestLifecycle::Closed;
    closed.request.as_mut().unwrap().number = 7;
    let mut merged = draft.clone();
    merged.lifecycle = RequestLifecycle::Merged;
    merged.request.as_mut().unwrap().number = 6;
    StackStatusReport::open_requests(
        kind,
        RequestRepository {
            host: host.to_owned(),
            slug: repository.to_owned(),
        },
        vec![row, draft, closed, merged],
    )
}
