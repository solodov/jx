use super::*;

#[path = "stack_gitlab_reviewers.rs"]
mod reviewers;

const PARENT_BRANCH: &str = "example.user/00-parentaa";
const CHILD_BRANCH: &str = "example.user/01-childaaa";

#[test]
fn stack_plan_uses_local_gitlab_facts_without_api_credentials() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices::default();
    let result =
        run_with_args_and_services(["jx", "stack", "plan"], &environment, &services).unwrap();
    assert_eq!(result.exit_code, 0);
    assert_eq!(services.stack_plan_selections.borrow().len(), 1);
    assert!(services.fetch_origin_roots.borrow().is_empty());
}

#[test]
fn gitlab_stack_move_no_sync_repairs_saved_ancestry_offline() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let repository = RequestRepository {
        host: "gitlab.com".to_owned(),
        slug: "example/platform/service".to_owned(),
    };
    let mut parent = pull_request_choice_record(41, "Parent", PARENT_BRANCH, "main", false);
    let mut child = pull_request_choice_record(42, "Child", CHILD_BRANCH, PARENT_BRANCH, true);
    parent.html_url = Some(repository.request_url(41));
    child.html_url = Some(repository.request_url(42));
    let metadata = upsert_stack_metadata_pull_requests(&[parent, child], &StackMetadata::default());
    write_origin_stack_metadata(&workspace.path(), &repository, &metadata).unwrap();
    let services = FakeServices {
        local_stack_branches: RefCell::new(vec![vec![LocalStackBranch {
            branch: CHILD_BRANCH.to_owned(),
            base_branch: "main".to_owned(),
            parent_branch: None,
            title: "Child".to_owned(),
            commit_id: "bbbbbbbb".to_owned(),
        }]]),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        ["jx", "stack", "--trunk", "--no-sync"],
        &environment,
        &services,
    )
    .unwrap();

    assert_eq!(
        result.stdout,
        "Moved current stack from a1b2c3d4 onto trunk\n"
    );
    assert_eq!(
        *services.stack_move_requests.borrow(),
        [(Vec::new(), StackMoveTarget::Trunk)]
    );
    assert!(services.fetch_origin_roots.borrow().is_empty());
    assert!(services.push_syncable_revision_requests.borrow().is_empty());
    assert!(services.gitlab_sync_requests.borrow().is_empty());
    assert!(services.gitlab_publish_requests.borrow().is_empty());
    let saved =
        read_origin_stack_metadata(&workspace.path(), &repository, StackMetadataTrust::Verified)
            .unwrap();
    let child = saved
        .nodes
        .iter()
        .find(|node| node.pull_request == Some(42))
        .unwrap();
    assert_eq!(child.base_branch, "main");
    assert!(child.parent_branch.is_none());
    assert_eq!(
        child.url.as_deref(),
        Some(repository.request_url(42).as_str())
    );
    assert!(child.draft);
}

#[test]
fn gitlab_stack_move_requires_no_sync_and_refuses_foreign_metadata_before_rebasing() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let foreign = RequestRepository {
        host: "gitlab.com".to_owned(),
        slug: "other/project".to_owned(),
    };
    let mut request = pull_request_choice_record(42, "Child", CHILD_BRANCH, "main", true);
    request.html_url = Some(foreign.request_url(42));
    let metadata = upsert_stack_metadata_pull_requests(&[request], &StackMetadata::default());
    write_origin_stack_metadata(&workspace.path(), &foreign, &metadata).unwrap();
    let services = FakeServices::default();

    let synced = run_with_args_and_services(["jx", "stack", "--trunk"], &environment, &services);
    assert!(matches!(
        synced,
        Err(CommandError::GitLabStackMoveRequiresNoSync)
    ));
    let local = run_with_args_and_services(
        ["jx", "stack", "--trunk", "--no-sync"],
        &environment,
        &services,
    );
    assert!(matches!(
        local,
        Err(CommandError::Repository(
            RepositoryError::StackMetadataOriginChanged { .. }
        ))
    ));
    assert!(services.stack_move_requests.borrow().is_empty());
    assert!(services.fetch_origin_roots.borrow().is_empty());
    assert_eq!(read_stack_metadata(&workspace.path()).unwrap(), metadata);
}

#[test]
fn verified_gitlab_stack_supports_offline_show_open_and_cached_number_selection() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let known_url = "https://gitlab.com/example/platform/service/-/merge_requests/42";
    let mut saved = pull_request_choice_record(42, "Known draft", CHILD_BRANCH, "main", true);
    saved.html_url = Some(known_url.to_owned());
    let mut foreign = pull_request_choice_record(17, "Wrong origin", "foreign", "main", false);
    foreign.html_url = Some("https://gitlab.com/other/project/-/merge_requests/17".to_owned());
    let metadata = domain::upsert_stack_metadata_pull_requests(
        &[saved.clone(), foreign],
        &StackMetadata::default(),
    );
    write_stack_metadata(&workspace.path(), &metadata).unwrap();

    let services = FakeServices::default();
    let show =
        run_with_args_and_services(["jx", "stack", "show"], &environment, &services).unwrap();
    assert!(show.stdout.contains("Known draft"));
    assert!(!show.stdout.contains("Wrong origin"));
    for command in ["open", "-i"] {
        let open = run_with_args_and_services(
            ["jx", "stack", command, "--print"],
            &environment,
            &services,
        )
        .unwrap();
        assert_eq!(open.stdout, format!("{known_url}\n"));
    }
    assert!(services.opened_urls.borrow().is_empty());
    assert!(services.gitlab_stack_status_requests.borrow().is_empty());
    assert_eq!(read_stack_metadata(&workspace.path()).unwrap(), metadata);

    let metadata = domain::upsert_stack_metadata_pull_requests(&[saved], &StackMetadata::default());
    write_stack_metadata(&workspace.path(), &metadata).unwrap();
    let mut facts = publish_facts();
    facts.publish_indexes = vec![1];
    let commit = facts.nodes[1].workspace.target_change.commit_id.clone();
    let services = FakeServices {
        stack_publish_facts_by_revision: BTreeMap::from([(commit.clone(), facts)]),
        local_bookmark_commit_ids: BTreeMap::from([(CHILD_BRANCH.to_owned(), commit.clone())]),
        ..FakeServices::default()
    };
    let result = run_with_args_and_services(
        ["jx", "stack", "pub", "-r", "42", "--draft=42"],
        &environment,
        &services,
    )
    .unwrap();
    assert_eq!(result.exit_code, 0);
    assert_eq!(
        services.local_bookmark_commit_requests.borrow().as_slice(),
        [CHILD_BRANCH, CHILD_BRANCH]
    );
    assert_eq!(
        services.gitlab_publish_requests.borrow()[0].title,
        "Draft: Child title"
    );
}

#[test]
fn gitlab_publish_refuses_stack_metadata_bound_to_a_different_origin() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let saved = RequestRepository {
        host: "gitlab.com".to_owned(),
        slug: "other/platform/service".to_owned(),
    };
    let mut request = pull_request_choice_record(42, "Draft", CHILD_BRANCH, "main", true);
    request.html_url = Some(saved.request_url(request.number));
    let metadata =
        domain::upsert_stack_metadata_pull_requests(&[request], &StackMetadata::default());
    write_origin_stack_metadata(&workspace.path(), &saved, &metadata).unwrap();

    let services = FakeServices::default();
    let result =
        run_with_args_and_services(["jx", "stack", "pub", "--yes"], &environment, &services);
    assert!(matches!(
        result,
        Err(CommandError::Repository(
            RepositoryError::StackMetadataOriginChanged { .. }
        ))
    ));
    assert!(services.stack_publish_selections.borrow().is_empty());
    assert!(services.push_bookmark_calls.borrow().is_empty());
    assert!(services.gitlab_publish_requests.borrow().is_empty());
    assert_eq!(read_stack_metadata(&workspace.path()).unwrap(), metadata);
}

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
fn stack_publish_draft_uses_the_same_visible_interface_on_both_hosts() {
    let [(github, github_preview, github_questions), (gitlab, gitlab_preview, gitlab_questions)] =
        [
            "ssh://git@github.com/example-owner/example-repo.git",
            "git@gitlab.com:example/platform/service.git",
        ]
        .map(|origin| {
            let workspace = TestWorkspace::new();
            workspace.write_git_config(&format!("[remote \"origin\"]\n    url = {origin}\n"));
            let environment = RuntimeEnvironment::new(
                workspace.path(),
                [("GH_TOKEN".to_owned(), "test-token".to_owned())],
            );
            let mut facts = publish_facts();
            facts.publish_indexes = vec![1];
            facts.nodes[1].workspace.change_lines = vec!["M src/example.rs".to_owned()];
            let services = FakeServices {
                stack_publish_facts: Some(facts),
                ..FakeServices::default()
            };
            let ui = PublishUi::default();
            let result = run_with_args_and_progress(
                ["jx", "stack", "pub", "-d"],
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
            (result, ui.preview.into_inner(), ui.questions.into_inner())
        });

    assert_eq!(github.exit_code, 0);
    assert_eq!(gitlab.exit_code, 0);
    assert_eq!(github_questions, ["Create draft?"]);
    assert_eq!(gitlab_questions, github_questions);
    assert_eq!(
        without_publish_links(&gitlab_preview),
        without_publish_links(&github_preview).replace("example-user/", "example.user/"),
    );
    assert!(gitlab_preview.contains("/-/tree/example.user%2F01-childaaa"));
    assert!(gitlab_preview.contains("Child title\n\nChild description"));
    assert!(gitlab_preview.contains("src/example.rs"));
    assert!(gitlab_preview.contains("Reviewers: none (draft)"));
    assert_eq!(without_publish_links(&github.stdout), "Created #42\n");
    assert_eq!(without_publish_links(&gitlab.stdout), "Created #1\n");
    assert!(gitlab
        .stdout
        .contains("gitlab.com/example/platform/service/-/merge_requests/1"));
}

#[test]
fn gitlab_publish_preserves_or_overrides_existing_readiness() {
    for (flag, was_draft, local_title, expected_title, question) in [
        (
            None,
            true,
            "Child title",
            "Draft: Child title",
            "Update draft?",
        ),
        (
            Some("-d"),
            false,
            "Child title",
            "Draft: Child title",
            "Update and mark draft?",
        ),
        (
            Some("--ready"),
            true,
            "[Draft] Child title",
            "Child title",
            "Update and mark ready?",
        ),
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
                    reviewers: vec![crate::gitlab::GitLabReviewer {
                        id: 7,
                        username: "alice".to_owned(),
                        name: Some("Alice Example".to_owned()),
                    }],
                },
            )]),
            ..FakeServices::default()
        };

        let ui = PublishUi::default();
        let result = run_with_args_and_progress(
            ["jx", "stack", "pub"].into_iter().chain(flag),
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
        assert_eq!(ui.questions.borrow().as_slice(), [question]);
        let expected_reviewers = if flag == Some("--ready") {
            "Reviewers: Alice Example\n"
        } else {
            "Reviewers: Alice Example (unchanged)\n"
        };
        assert!(ui.preview.borrow().contains(expected_reviewers));
        assert!(services.gitlab_reviewer_queries.borrow().is_empty());
        assert_eq!(without_publish_links(&result.stdout), "Updated #42\n");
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
fn gitlab_publishing_a_child_keeps_its_parent_branch_without_refreshing_descriptions() {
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
        gitlab_existing_requests: BTreeMap::from([(
            PARENT_BRANCH.to_owned(),
            existing_gitlab_parent(),
        )]),
        ..FakeServices::default()
    };

    let result =
        run_with_args_and_services(["jx", "stack", "publish", "--yes"], &environment, &services)
            .unwrap();

    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert!(!result.stdout.contains("Stack: refreshed stack context"));
    let publishes = services.gitlab_publish_requests.borrow();
    assert_eq!(publishes.len(), 1);
    assert_eq!(publishes[0].source_branch, CHILD_BRANCH);
    assert_eq!(publishes[0].target_branch, PARENT_BRANCH);
    assert_eq!(publishes[0].description, "Child description");
    assert_eq!(
        services.push_bookmark_calls.borrow().as_slice(),
        [CHILD_BRANCH]
    );
    let saved = read_stack_metadata(&workspace.path()).unwrap();
    assert_eq!(
        saved
            .nodes
            .iter()
            .find(|node| node.branch == CHILD_BRANCH)
            .unwrap()
            .parent_pull_request,
        Some(42)
    );
}

fn existing_gitlab_parent() -> GitLabMergeRequest {
    GitLabMergeRequest {
        iid: 42,
        title: "Parent title".to_owned(),
        description: Some("Parent prose\n\n<!-- jx-stack:start -->\nObsolete stack list\n<!-- jx-stack:end -->\n\nParent follow-up".to_owned()),
        target_branch: "main".to_owned(),
        source_branch: PARENT_BRANCH.to_owned(),
        source_project_id: Some(1),
        target_project_id: 1,
        state: "opened".to_owned(),
        draft: false,
        reviewers: Vec::new(),
    }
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
                reviewers: Vec::new(),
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
fn both_providers_save_successes_when_a_later_request_fails() {
    for (origin, user, number) in [
        (
            "https://github.com/example-owner/example-repo.git",
            "example-user",
            42,
        ),
        (
            "git@gitlab.com:example/platform/service.git",
            "example.user",
            1,
        ),
    ] {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(&format!("[remote \"origin\"]\n    url = {origin}\n"));
        let environment = RuntimeEnvironment::new(workspace.path(), []);
        let child = format!("{user}/01-childaaa");
        let services = FakeServices {
            stack_publish_facts: Some(publish_facts()),
            github_reject_publish_branch: Some(child.clone()),
            gitlab_reject_branch: Some(child.clone()),
            ..FakeServices::default()
        };
        let result = run_with_args_and_services(
            ["jx", "stack", "publish", "--apply-to-stack"],
            &environment,
            &services,
        )
        .unwrap();

        assert_eq!(result.exit_code, 1, "{origin}: {}", result.stdout);
        assert!(without_publish_links(&result.stdout).contains(&format!("Created #{number}")));
        assert!(result
            .stdout
            .contains(&format!("publishing `{child}` failed")));
        let metadata = read_stack_metadata(&workspace.path()).unwrap();
        assert_eq!(metadata.nodes.len(), 1);
        assert_eq!(metadata.nodes[0].branch, format!("{user}/00-parentaa"));
        assert_eq!(metadata.nodes[0].pull_request, Some(number));
        assert!(services.sync_pull_request_pushes.borrow().is_empty());
    }
}

#[test]
fn declining_every_update_leaves_both_providers_unchanged() {
    for (origin, user) in [
        (
            "https://github.com/example-owner/example-repo.git",
            "example-user",
        ),
        (
            "git@gitlab.com:example/platform/service.git",
            "example.user",
        ),
    ] {
        for apply_to_stack in [false, true] {
            let workspace = TestWorkspace::new();
            workspace.write_git_config(&format!("[remote \"origin\"]\n    url = {origin}\n"));
            let environment = RuntimeEnvironment::new(workspace.path(), []);
            let parent = format!("{user}/00-parentaa");
            let child = format!("{user}/01-childaaa");
            let parent_request = existing_gitlab_parent();
            let services = FakeServices {
                stack_publish_facts: Some(publish_facts()),
                pull_requests_by_head: BTreeMap::from([
                    (
                        parent.clone(),
                        pull_request_choice_record(42, "Parent", &parent, "main", false),
                    ),
                    (
                        child.clone(),
                        pull_request_choice_record(43, "Child", &child, &parent, false),
                    ),
                ]),
                gitlab_existing_requests: BTreeMap::from([
                    (PARENT_BRANCH.to_owned(), parent_request.clone()),
                    (
                        CHILD_BRANCH.to_owned(),
                        GitLabMergeRequest {
                            iid: 43,
                            title: "Child title".to_owned(),
                            source_branch: CHILD_BRANCH.to_owned(),
                            target_branch: PARENT_BRANCH.to_owned(),
                            ..parent_request
                        },
                    ),
                ]),
                ..FakeServices::default()
            };
            let confirmer = SequencePullRequestConfirmer::new([false, false]);
            let mut args = vec!["jx", "stack", "publish"];
            if apply_to_stack {
                args.push("--apply-to-stack");
            }
            let result = run_with_args_and_prompts(
                args,
                &environment,
                &services,
                &SelectAllReviewers,
                &confirmer,
            )
            .unwrap();
            assert_eq!(result.stdout, "cancelled\n", "{origin}");
            assert!(services.push_bookmark_calls.borrow().is_empty());
            assert!(services.published_plans.borrow().is_empty());
            assert!(services.metadata_only_plans.borrow().is_empty());
            assert!(services.gitlab_publish_requests.borrow().is_empty());
            assert!(services.sync_pull_request_pushes.borrow().is_empty());
            assert!(!workspace.path().join(".jx/stack.toml").exists());
        }
    }
}

#[test]
fn gitlab_publish_cleans_the_selected_mr_and_does_not_touch_a_declined_child() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let parent = existing_gitlab_parent();
    let child = GitLabMergeRequest {
        iid: 43,
        title: "Remote child title".to_owned(),
        description: parent.description.clone(),
        source_branch: CHILD_BRANCH.to_owned(),
        target_branch: PARENT_BRANCH.to_owned(),
        ..parent.clone()
    };
    let services = FakeServices {
        stack_publish_facts: Some(publish_facts()),
        gitlab_existing_requests: BTreeMap::from([
            (PARENT_BRANCH.to_owned(), parent),
            (CHILD_BRANCH.to_owned(), child),
        ]),
        ..FakeServices::default()
    };
    let confirmer = SequencePullRequestConfirmer::new([true, false]);
    let result = run_with_args_and_prompts(
        ["jx", "stack", "publish", "--apply-to-stack"],
        &environment,
        &services,
        &SelectAllReviewers,
        &confirmer,
    )
    .unwrap();

    assert_eq!(result.exit_code, 0, "{}", result.stdout);
    assert_eq!(
        services.push_bookmark_calls.borrow().as_slice(),
        [PARENT_BRANCH]
    );
    let publishes = services.gitlab_publish_requests.borrow();
    assert_eq!(publishes.len(), 1);
    assert_eq!(publishes[0].source_branch, PARENT_BRANCH);
    assert_eq!(publishes[0].target_branch, "main");
    assert_eq!(publishes[0].description, "Parent prose\n\nParent follow-up");
    assert!(!result.stdout.contains("Stack: refreshed stack context"));
}

#[test]
fn gitlab_publish_does_not_push_when_confirmation_is_declined() {
    let workspace = gitlab_workspace();
    let environment = RuntimeEnvironment::new(workspace.path(), []);
    let services = FakeServices {
        stack_publish_facts: Some(publish_facts()),
        ..FakeServices::default()
    };
    let confirmer = SequencePullRequestConfirmer::new([false]);
    let result = run_with_args_and_prompts(
        ["jx", "stack", "publish", "--apply-to-stack"],
        &environment,
        &services,
        &SelectAllReviewers,
        &confirmer,
    )
    .unwrap();

    assert_eq!(result.stdout, "cancelled\n");
    assert_eq!(confirmer.titles.borrow().as_slice(), ["Parent title"]);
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

#[derive(Default)]
struct PublishUi {
    preview: std::cell::RefCell<String>,
    questions: std::cell::RefCell<Vec<String>>,
}

impl PullRequestPreviewer for PublishUi {
    fn show_preview(
        &self,
        plan: &PullRequestPreview<'_>,
        current_dir: &Path,
        prepare_effects: &[PullRequestEventEffect],
        display_names: &BTreeMap<String, String>,
    ) -> Result<(), JjError> {
        self.preview
            .borrow_mut()
            .push_str(&render_pull_request_preview(
                plan,
                current_dir,
                prepare_effects,
                display_names,
                OutputMode::plain(),
            )?);
        Ok(())
    }
}

impl PullRequestConfirmer for PublishUi {
    fn confirm_pull_request(
        &self,
        plan: &PullRequestPreview<'_>,
    ) -> Result<bool, PullRequestConfirmationError> {
        self.questions
            .borrow_mut()
            .push(pull_request_confirmation_prompt(plan));
        Ok(true)
    }
}

fn without_publish_links(output: &str) -> String {
    let mut chunks = output.split("\x1b]8;;");
    let mut visible = chunks.next().unwrap_or_default().to_owned();
    for chunk in chunks {
        visible.push_str(chunk.split_once("\x1b\\").unwrap().1);
    }
    visible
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
