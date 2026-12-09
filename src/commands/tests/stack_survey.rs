use super::*;

#[test]
fn survey_applies_existing_repo_globs_and_reports_both_providers() {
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
        stack_survey_reports: BTreeMap::from([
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
    let roots = services.stack_survey_roots.borrow();
    assert_eq!(roots.len(), 2);
    assert!(roots.contains(&github) && roots.contains(&gitlab));
    assert!(!excluded.join(".jx/stack.toml").exists());
    assert!(!github.join(".jx/stack.toml").exists());
    assert!(!gitlab.join(".jx/stack.toml").exists());
}

#[test]
fn current_survey_does_not_load_or_update_the_personal_stack_file() {
    let workspace = TestWorkspace::new();
    workspace.write_git_config("[remote \"origin\"]\nurl = git@gitlab.com:example/service.git\n");
    let malformed_metadata = "not valid toml !\n";
    workspace.write_file(".jx/stack.toml", malformed_metadata);
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        stack_survey_reports: BTreeMap::from([(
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

    assert!(result.stdout.lines().any(|line| line.ends_with("Bob")));
    assert!(result.stdout.contains("/-/merge_requests/9"));
    assert_eq!(
        fs::read_to_string(workspace.path().join(".jx/stack.toml")).unwrap(),
        malformed_metadata
    );
    assert!(services.gitlab_stack_status_requests.borrow().is_empty());
}

#[test]
fn current_github_survey_uses_display_names_without_changing_json_authors() {
    let workspace = TestWorkspace::new();
    workspace.write_git_config("[remote \"origin\"]\nurl = git@github.com:example/service.git\n");
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        stack_survey_reports: BTreeMap::from([(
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
    assert!(human.stdout.lines().any(|line| line.ends_with("Alice")));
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
fn both_providers_emit_selectable_survey_rows_with_shared_status_cells() {
    let entries = [
        GlobalStackStatusEntry::survey(
            None,
            "/github".into(),
            "~/github".to_owned(),
            Ok(report("github", "example/service", "alice")),
        ),
        GlobalStackStatusEntry::survey(
            None,
            "/gitlab".into(),
            "~/gitlab".to_owned(),
            Ok(report("gitlab", "example/service", "bob")),
        ),
    ];
    let frame = render_global_stack_status(
        &entries,
        2,
        Path::new("/caller"),
        false,
        Some(90),
        PullRequestTableLayout::FitTerminal,
        &BTreeMap::from([
            ("alice".to_owned(), "Alice Reviewer".to_owned()),
            ("bob".to_owned(), "Wrong Provider".to_owned()),
        ]),
    );
    assert_eq!(frame.rows.len(), 2);
    for (row, (link, author)) in frame.rows.iter().zip([("9", "Alice"), ("!9", "Bob")]) {
        let line = frame.text.lines().nth(row.line).unwrap();
        assert!(line.contains(&osc8_link(&row.target.url, link)));
        assert!(line.contains("✓   ✓"));
        assert!(line.ends_with(author), "{line:?}");
        assert!(!line.contains("topic → main"));
        assert!(row.target.action_context.is_none());
    }
}

fn report(provider: &'static str, repository: &str, author: &str) -> StackSurveyReport {
    let (host, path) = if provider == "github" {
        ("github.com", "pull")
    } else {
        ("gitlab.com", "-/merge_requests")
    };
    let url = format!("https://{host}/{repository}");
    StackSurveyReport {
        provider,
        repository: repository.to_owned(),
        rows: vec![StackSurveyRow {
            number: 9,
            title: "Example".to_owned(),
            author: Some(author.to_owned()),
            author_display_name: (provider == "gitlab").then(|| "Bob Reviewer".to_owned()),
            branch: "topic".to_owned(),
            target_branch: "main".to_owned(),
            url: format!("{url}/{path}/9"),
            same_repository: true,
            draft: false,
            check_status: Some("success".to_owned()),
            review_status: Some("approved".to_owned()),
            merge_status: None,
            parent: None,
            depth: 0,
        }],
        url,
    }
}
