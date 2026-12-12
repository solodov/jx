use super::*;

const GITHUB: (&str, &str, &str, &str) = (
    "https://github.com/example-owner/example-repo.git",
    "https://github.com/Example-Owner/example-repo/pull/42",
    "github.com",
    "example-owner/example-repo",
);
const GITLAB: (&str, &str, &str, &str) = (
    "git@gitlab.com:example/group/project.git",
    "https://gitlab.com/example/group/project/-/merge_requests/42",
    "gitlab.com",
    "example/group/project",
);

#[test]
fn readiness_only_updates_exact_requests_without_publishing_or_touching_git() {
    for (remote, url, host, slug) in [GITHUB, GITLAB] {
        let workspace = TestWorkspace::new();
        workspace.write_git_config(&format!("[remote \"origin\"]\n    url = {remote}\n"));
        let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
        for (flag, draft, changed, message) in [
            ("--ready", false, true, "Marked"),
            ("--draft", true, true, "Moved"),
            ("--ready", false, false, "already ready"),
        ] {
            let services = FakeServices {
                readiness_unchanged: !changed,
                ..Default::default()
            };
            let result = run_with_args_and_services(
                ["jx", "stack", "pub", "--readiness-only", url, flag, "--yes"],
                &environment,
                &services,
            )
            .unwrap();
            assert_eq!(result.exit_code, 0);
            assert!(result.stdout.contains(message));
            assert_eq!(
                *services.readiness_requests.borrow(),
                [(
                    RequestRepository {
                        host: host.to_owned(),
                        slug: slug.to_owned(),
                    },
                    42,
                    draft
                )]
            );
            assert!(services.stack_publish_selections.borrow().is_empty());
            assert!(services.published_plans.borrow().is_empty());
            assert!(services.gitlab_publish_requests.borrow().is_empty());
            assert!(services.push_bookmark_calls.borrow().is_empty());
            assert!(services.check_command_calls.borrow().is_empty());
            assert!(!workspace.path().join(".jx/stack.toml").exists());
        }
    }
}

#[test]
fn readiness_only_rejects_a_wrong_origin_before_any_api_call() {
    let workspace = TestWorkspace::new();
    workspace.write_git_config(&format!("[remote \"origin\"]\n    url = {}\n", GITLAB.0));
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let services = FakeServices::default();
    for url in [
        GITHUB.1,
        "https://gitlab.com/another/project/-/merge_requests/42",
        "42",
    ] {
        let error = run_with_args_and_services(
            [
                "jx",
                "stack",
                "pub",
                "--readiness-only",
                url,
                "--ready",
                "--yes",
            ],
            &environment,
            &services,
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("request URL on the current origin"));
    }
    assert!(services.readiness_requests.borrow().is_empty());
    assert!(services.stack_publish_selections.borrow().is_empty());
}

#[test]
fn readiness_only_requires_one_unqualified_transition_and_disallows_publish_options() {
    for extra in [
        vec![],
        vec!["--ready"],
        vec!["--yes"],
        vec!["--yes", "--ready", "--draft"],
        vec!["--yes", "--ready=@"],
        vec!["--yes", "--draft", "-r", "@"],
        vec!["--yes", "--ready", "--reviewer", "someone"],
        vec!["--yes", "--draft", "--apply-to-stack"],
    ] {
        let args = ["jx", "stack", "pub", "--readiness-only", GITHUB.1]
            .into_iter()
            .chain(extra);
        let result = cli()
            .try_get_matches_from(args)
            .and_then(|matches| CommandRequest::from_matches(&matches));
        assert!(result.is_err());
    }
}
