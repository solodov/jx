use super::*;

use crate::gitlab::GitLabReviewer;

#[test]
fn gitlab_publish_offers_matching_path_reviewers_and_accepts_explicit_users() {
    let workspace = gitlab_workspace();
    workspace.write_home_file(
        ".config/jx/config.toml",
        r#"
[[repo.rules]]
repo = "example/platform/*"

[[repo.rules.path_reviewers]]
paths = ["src/**"]
reviewers = ["file-owner", "GitHubOrg/backend"]

[[repo.rules.path_reviewers]]
paths = ["docs/**"]
reviewers = ["docs-owner"]

[[repo.rules]]
repo = "github-org/*"

[[repo.rules.path_reviewers]]
paths = ["src/**"]
reviewers = ["unrelated-owner"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let mut facts = child_publish_facts();
    facts.nodes[1].workspace.changed_files = vec!["src/example.rs".to_owned()];
    let services = FakeServices {
        stack_publish_facts: Some(facts),
        gitlab_reviewer_directory: vec![
            account(41, "alice", "Alice Example"),
            account(31, "file-owner", "Sam Owner"),
        ],
        ..FakeServices::default()
    };
    let ui = PublishUi::default();
    let result = run_with_args_and_progress(
        ["jx", "stack", "pub", "-R", "Alice"],
        &environment,
        &services,
        &NoProgress,
        PromptHandlers {
            pull_request_previewer: &ui,
            pull_request_confirmer: &ui,
            ..test_prompt_handlers()
        },
        OutputMode::plain(),
    )
    .unwrap();

    assert_eq!(result.exit_code, 0);
    assert!(ui
        .preview
        .borrow()
        .contains("Reviewers: Alice Example, Sam Owner"));
    assert_eq!(
        services.gitlab_reviewer_queries.borrow().as_slice(),
        [(
            "example/platform/service".to_owned(),
            vec!["alice".to_owned(), "file-owner".to_owned()]
        )],
    );
    assert_eq!(
        services.gitlab_publish_requests.borrow()[0].reviewer_ids,
        Some(vec![31, 41])
    );
}

#[test]
fn gitlab_stack_reviewer_flags_apply_to_ready_and_draft_requests() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let facts = publish_facts();
    let mut parent = facts.clone();
    parent.publish_indexes = vec![0];
    let services = FakeServices {
        stack_publish_facts: Some(facts),
        stack_publish_facts_by_revision: BTreeMap::from([("parent".to_owned(), parent)]),
        gitlab_reviewer_directory: vec![account(41, "alice", "Alice Example")],
        ..FakeServices::default()
    };

    let result = run_with_args_and_reviewer_selector(
        [
            "jx",
            "stack",
            "pub",
            "-A",
            "-d",
            "--ready=parent",
            "-R",
            "alice",
        ],
        &environment,
        &services,
        &CheckedReviewerSelector,
    )
    .unwrap();

    assert_eq!(result.exit_code, 0);
    let requests = services.gitlab_publish_requests.borrow();
    assert_eq!(requests[0].reviewer_ids, Some(vec![41]));
    assert_eq!(requests[1].reviewer_ids, Some(vec![41]));
}

#[test]
fn gitlab_pub_draft_with_reviewer_creates_a_draft_without_opening_the_picker() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        stack_publish_facts: Some(child_publish_facts()),
        gitlab_reviewer_directory: vec![account(41, "eric602", "Eric")],
        ..FakeServices::default()
    };
    let ui = PublishUi::default();

    let result = run_with_args_and_progress(
        ["jx", "stack", "pub", "-d", "--reviewer", "eric602"],
        &environment,
        &services,
        &NoProgress,
        PromptHandlers {
            pull_request_previewer: &ui,
            pull_request_confirmer: &ui,
            reviewer_selector: &CancellingReviewerSelector,
            ..test_prompt_handlers()
        },
        OutputMode::plain(),
    )
    .unwrap();

    assert_eq!(result.exit_code, 0);
    assert_eq!(ui.questions.borrow().as_slice(), ["Create draft?"]);
    assert!(ui
        .preview
        .borrow()
        .contains("Reviewers: Eric (explicit draft request)"));
    let requests = services.gitlab_publish_requests.borrow();
    assert_eq!(requests[0].title, "Draft: Child title");
    assert_eq!(requests[0].reviewer_ids, Some(vec![41]));
}

#[test]
fn gitlab_draft_reviewer_flags_add_to_existing_reviewers() {
    for explicit in [false, true] {
        let workspace = gitlab_workspace();
        let environment = RuntimeEnvironment::new(workspace.path(), []);
        let services = FakeServices {
            stack_publish_facts: Some(child_publish_facts()),
            gitlab_existing_requests: BTreeMap::from([(
                CHILD_BRANCH.to_owned(),
                existing_child(vec![account(7, "bob", "Bob Example")]),
            )]),
            gitlab_reviewer_directory: vec![account(41, "alice", "Alice Example")],
            ..FakeServices::default()
        };
        let mut args = vec!["jx", "stack", "pub", "-d"];
        if explicit {
            args.extend(["-R", "alice"]);
        }

        let result = run_with_args_and_reviewer_selector(
            args,
            &environment,
            &services,
            &CancellingReviewerSelector,
        )
        .unwrap();

        assert_eq!(result.exit_code, 0);
        assert_eq!(
            services.gitlab_publish_requests.borrow()[0].reviewer_ids,
            explicit.then(|| vec![7, 41]),
        );
        assert_eq!(
            services.gitlab_reviewer_queries.borrow().len(),
            usize::from(explicit)
        );
    }
}

#[test]
fn gitlab_reviewer_update_replaces_a_nonempty_selection_but_leaves_empty_selection_alone() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    for selected in [
        ReviewerSelection::default(),
        ReviewerSelection::new(["bob"], Vec::<String>::new()),
    ] {
        let services = FakeServices {
            stack_publish_facts: Some(child_publish_facts()),
            gitlab_existing_requests: BTreeMap::from([(
                CHILD_BRANCH.to_owned(),
                existing_child(vec![
                    account(5, "alice", "Alice Example"),
                    account(7, "bob", "Bob Example"),
                ]),
            )]),
            ..FakeServices::default()
        };
        let desired_ids = (!selected.is_empty()).then(|| vec![7]);

        let result = run_with_args_and_reviewer_selector(
            ["jx", "stack", "pub", "--ready"],
            &environment,
            &services,
            &FixedReviewerSelector { selected },
        )
        .unwrap();

        assert_eq!(result.exit_code, 0);
        assert_eq!(
            services.gitlab_publish_requests.borrow()[0].reviewer_ids,
            desired_ids
        );
        assert!(services.gitlab_reviewer_queries.borrow().is_empty());
    }
}

#[test]
fn gitlab_publish_rejects_an_unknown_selected_reviewer_or_team_before_pushing() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    for (reviewer, message) in [
        ("missing", "Could not find GitLab reviewer `missing`"),
        ("org/team", "select individual usernames instead"),
    ] {
        let services = FakeServices {
            stack_publish_facts: Some(child_publish_facts()),
            ..FakeServices::default()
        };

        let error = run_with_args_and_services(
            ["jx", "stack", "pub", "--yes", "-R", reviewer],
            &environment,
            &services,
        )
        .unwrap_err();

        assert!(error.to_string().contains(message));
        assert!(services.push_bookmark_calls.borrow().is_empty());
        assert!(services.gitlab_publish_requests.borrow().is_empty());
    }
}

#[test]
fn gitlab_reviewer_completion_offers_configured_users_offline() {
    let workspace = gitlab_workspace();
    workspace.write_home_file(
        ".config/jx/config.toml",
        r#"
[repo]
reviewers = ["common"]

[[repo.rules]]
repo = "example/platform/*"
reviewers = ["alice", "org/team"]

[[repo.rules]]
repo = "other/*"
reviewers = ["unrelated"]
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let services = FakeServices::default();

    let result = run_with_args_and_services(
        ["jx", "stack", "complete-reviewers"],
        &environment,
        &services,
    )
    .unwrap();

    assert_eq!(result.stdout, "common\nalice\n");
    assert!(services.gitlab_reviewer_queries.borrow().is_empty());
}

fn account(id: u64, username: &str, name: &str) -> GitLabReviewer {
    GitLabReviewer {
        id,
        username: username.to_owned(),
        name: Some(name.to_owned()),
    }
}

fn existing_child(reviewers: Vec<GitLabReviewer>) -> GitLabMergeRequest {
    GitLabMergeRequest {
        iid: 42,
        title: "Draft: Child title".to_owned(),
        description: None,
        target_branch: "main".to_owned(),
        source_branch: CHILD_BRANCH.to_owned(),
        source_project_id: Some(1),
        target_project_id: 1,
        state: "opened".to_owned(),
        draft: true,
        reviewers,
    }
}

fn child_publish_facts() -> StackPublishFacts {
    let mut facts = publish_facts();
    facts.publish_indexes = vec![1];
    facts
}
