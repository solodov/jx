use super::*;

const PARENT_BRANCH: &str = "example.user/00-parentaa";
const CHILD_BRANCH: &str = "example.user/01-childaaa";

#[test]
fn gitlab_publish_defaults_to_one_merge_request() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let mut facts = publish_facts();
    facts.publish_indexes = vec![1];
    let services = FakeServices {
        stack_publish_facts: Some(facts),
        ..FakeServices::default()
    };

    let result =
        run_with_args_and_services(["jx", "stack", "publish", "--yes"], &environment, &services)
            .unwrap();

    assert_eq!(result.exit_code, 0);
    assert_eq!(
        *services.stack_publish_selections.borrow(),
        [StackPublishSelection::ExplicitRevisions {
            revisions: vec!["@".to_owned()]
        }]
    );
    let requests = services.gitlab_publish_requests.borrow();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].source_branch, CHILD_BRANCH);
    assert_eq!(requests[0].target_branch, "main");
    assert_eq!(requests[0].description, "Child description");
    assert!(result
        .stdout
        .contains("https://gitlab.com/example/platform/service/-/merge_requests/1"));
}

#[test]
fn gitlab_publish_alias_creates_a_draft_merge_request_with_short_flag() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let mut facts = publish_facts();
    facts.publish_indexes = vec![1];
    let services = FakeServices {
        stack_publish_facts: Some(facts),
        ..FakeServices::default()
    };

    let result =
        run_with_args_and_services(["jx", "stack", "pub", "-d"], &environment, &services).unwrap();

    assert_eq!(result.exit_code, 0);
    let requests = services.gitlab_publish_requests.borrow();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].title, "Draft: Child title");
    assert_eq!(requests[0].description, "Child description");
    assert!(result.stdout.starts_with("Created "));
}

#[test]
fn gitlab_publish_preserves_or_overrides_existing_readiness() {
    for (flag, was_draft, local_title, expected_title) in [
        (None, true, "Child title", "Draft: Child title"),
        (Some("-d"), false, "Child title", "Draft: Child title"),
        (Some("--ready"), true, "[Draft] Child title", "Child title"),
    ] {
        let workspace = gitlab_workspace();
        let environment = RuntimeEnvironment::new(workspace.path(), []);
        let mut facts = publish_facts();
        facts.publish_indexes = vec![1];
        facts.nodes[1].workspace.target_change.description = local_title.to_owned();
        let services = FakeServices {
            stack_publish_facts: Some(facts),
            gitlab_existing_requests: BTreeMap::from([(
                CHILD_BRANCH.to_owned(),
                GitLabMergeRequest {
                    iid: 42,
                    title: if was_draft {
                        "Draft: Old title"
                    } else {
                        "Old title"
                    }
                    .to_owned(),
                    description: None,
                    target_branch: "main".to_owned(),
                    source_branch: CHILD_BRANCH.to_owned(),
                    source_project_id: Some(1),
                    target_project_id: 1,
                    state: "opened".to_owned(),
                    draft: was_draft,
                },
            )]),
            ..FakeServices::default()
        };

        let result = run_with_args_and_services(
            ["jx", "stack", "pub"].into_iter().chain(flag),
            &environment,
            &services,
        )
        .unwrap();

        assert_eq!(result.exit_code, 0);
        assert!(result.stdout.starts_with("Updated "));
        assert!(result.stdout.contains("/merge_requests/42"));
        let requests = services.gitlab_publish_requests.borrow();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].title, expected_title);
    }
}

#[test]
fn gitlab_publish_readiness_revset_overrides_the_stack_default() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let facts = publish_facts();
    let mut parent = facts.clone();
    parent.publish_indexes = vec![0];
    let services = FakeServices {
        stack_publish_facts: Some(facts),
        stack_publish_facts_by_revision: BTreeMap::from([("parent".to_owned(), parent)]),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        [
            "jx",
            "stack",
            "pub",
            "--apply-to-stack",
            "-d",
            "--ready=parent",
        ],
        &environment,
        &services,
    )
    .unwrap();

    assert_eq!(result.exit_code, 0);
    let requests = services.gitlab_publish_requests.borrow();
    assert_eq!(
        requests
            .iter()
            .map(|mr| mr.title.as_str())
            .collect::<Vec<_>>(),
        ["Parent title", "Draft: Child title"],
    );
}

#[test]
fn gitlab_publish_stack_reuses_the_parent_and_targets_its_branch_from_the_child() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        stack_publish_facts: Some(publish_facts()),
        gitlab_existing_requests: BTreeMap::from([(
            PARENT_BRANCH.to_owned(),
            GitLabMergeRequest {
                iid: 42,
                title: "Old title".to_owned(),
                description: None,
                target_branch: "main".to_owned(),
                source_branch: PARENT_BRANCH.to_owned(),
                source_project_id: Some(1),
                target_project_id: 1,
                state: "opened".to_owned(),
                draft: false,
            },
        )]),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        ["jx", "stack", "publish", "--apply-to-stack"],
        &environment,
        &services,
    )
    .unwrap();

    assert_eq!(result.exit_code, 0);
    let requests = services.gitlab_publish_requests.borrow();
    assert_eq!(
        requests
            .iter()
            .map(|mr| (mr.source_branch.as_str(), mr.target_branch.as_str()))
            .collect::<Vec<_>>(),
        [(PARENT_BRANCH, "main"), (CHILD_BRANCH, PARENT_BRANCH),]
    );
    assert!(requests.iter().all(|request| !request.remove_source_branch));
    assert!(result.stdout.starts_with("Updated "));
    assert!(result.stdout.contains("/merge_requests/42"));
    assert!(result.stdout.contains("\nCreated "));
    let metadata = read_stack_metadata(&workspace.path()).unwrap();
    let child = metadata
        .nodes
        .iter()
        .find(|node| node.branch == CHILD_BRANCH)
        .unwrap();
    assert_eq!(child.parent_branch.as_deref(), Some(PARENT_BRANCH));
    assert_eq!(child.parent_pull_request, Some(42));
    assert!(services.published_plans.borrow().is_empty());
}

#[test]
fn gitlab_publish_keeps_successful_merge_requests_when_a_later_one_fails() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        stack_publish_facts: Some(publish_facts()),
        gitlab_reject_branch: Some(CHILD_BRANCH.to_owned()),
        ..FakeServices::default()
    };
    let result = run_with_args_and_services(
        ["jx", "stack", "publish", "--apply-to-stack"],
        &environment,
        &services,
    )
    .unwrap();

    assert_eq!(result.exit_code, 1);
    assert!(result.stdout.contains("/merge_requests/1"));
    assert!(result
        .stdout
        .contains("publishing `example.user/01-childaaa` failed"));
    let metadata = read_stack_metadata(&workspace.path()).unwrap();
    assert_eq!(metadata.nodes.len(), 1);
    assert_eq!(metadata.nodes[0].branch, PARENT_BRANCH);
}

#[test]
fn gitlab_publish_does_not_push_when_confirmation_is_declined() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        stack_publish_facts: Some(publish_facts()),
        ..FakeServices::default()
    };
    let confirmer = FixedPullRequestConfirmer { confirmed: false };
    let result = run_with_args_and_prompts(
        ["jx", "stack", "publish", "--apply-to-stack"],
        &environment,
        &services,
        &SelectAllReviewers,
        &confirmer,
    )
    .unwrap();

    assert_eq!(result.stdout, "cancelled\n");
    assert!(services.push_bookmark_calls.borrow().is_empty());
    assert!(services.gitlab_publish_requests.borrow().is_empty());
}

#[test]
fn gitlab_publish_rejects_an_unpublished_target_before_pushing() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let mut facts = publish_facts();
    facts.publish_indexes = vec![1];
    facts.nodes[0]
        .workspace
        .local_bookmarks_at_target
        .push(PARENT_BRANCH.to_owned());
    let services = FakeServices {
        stack_publish_facts: Some(facts),
        gitlab_missing_branches: [PARENT_BRANCH.to_owned()].into(),
        ..FakeServices::default()
    };

    let error = run_with_args_and_services(
        ["jx", "stack", "publish", "-r", "@-"],
        &environment,
        &services,
    )
    .unwrap_err();
    assert!(error
        .to_string()
        .contains("Target branch `example.user/00-parentaa` was not found on GitLab"));
    assert!(services.push_bookmark_calls.borrow().is_empty());
}

fn gitlab_workspace() -> TestWorkspace {
    let workspace = TestWorkspace::new();
    workspace.write_git_config(
        "[remote \"origin\"]\n    url = git@gitlab.com:example/platform/service.git\n",
    );
    workspace
}

fn publish_facts() -> StackPublishFacts {
    let mut parent = workspace_facts();
    parent.stack_index = 0;
    parent.nearest_ancestor_bookmark = None;
    parent.target_change.change_id = "parentaa".to_owned();
    parent.target_change.description = "Parent title".to_owned();
    let mut child = parent.clone();
    child.stack_index = 1;
    child.target_change.change_id = "childaaa".to_owned();
    child.target_change.commit_id = "abcdabcdabcdabcd".to_owned();
    child.target_change.description = "Child title\n\nChild description".to_owned();
    StackPublishFacts {
        nodes: vec![
            crate::jj::StackPublishNodeFacts {
                workspace: parent,
                parent_index: None,
            },
            crate::jj::StackPublishNodeFacts {
                workspace: child,
                parent_index: Some(0),
            },
        ],
        publish_indexes: vec![0, 1],
        anchor_index: Some(1),
        metrics: Default::default(),
    }
}
