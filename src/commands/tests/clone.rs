use super::*;

#[test]
fn clone_uses_owner_rule_and_default_source_shorthand() {
    // Verifies: Clone resolves owner/repo shorthands through layout rules before invoking jj.
    let workspace = TestWorkspace::new();
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[layout]
default_root = "~/src"

[[layout.rules]]
source = "github"
owner = "example-owner"
root = "~/work"
path = "{repo}"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let expected_destination = workspace.path().join("work/example-repo");
    let services = FakeServices {
        expected_clone: Some((
            "git@github.com:example-owner/example-repo.git".to_owned(),
            expected_destination.clone(),
        )),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        ["jx", "clone", "example-owner/example-repo"],
        &environment,
        &services,
    )
    .expect("clone succeeds");

    assert_eq!(
        result.stdout,
        format!(
            "Cloned {} to ~/work/example-repo\n",
            osc8_link(
                "https://github.com/example-owner/example-repo",
                "git@github.com:example-owner/example-repo.git"
            )
        )
    );
}

#[test]
fn clone_infers_owner_from_current_layout_prefix() {
    // Verifies: Repo-only clone shorthands use the cwd when it supplies the configured slug prefix.
    let workspace = TestWorkspace::new_uninitialized_under("projects");
    workspace.write_home_file(
        ".config/jx/config.toml",
        r#"
[[layout.rules]]
source = "github"
owner = "example-owner"
root = "~/projects"
path = "{repo}"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let expected_destination = workspace.home.join("projects/example-tool");
    let services = FakeServices {
        expected_clone: Some((
            "git@github.com:example-owner/example-tool.git".to_owned(),
            expected_destination.clone(),
        )),
        ..FakeServices::default()
    };

    let result =
        run_with_args_and_services(["jx", "clone", "example-tool"], &environment, &services)
            .expect("clone succeeds");

    assert_eq!(
        result.stdout,
        format!(
            "Cloned {} to ~/projects/example-tool\n",
            osc8_link(
                "https://github.com/example-owner/example-tool",
                "git@github.com:example-owner/example-tool.git"
            )
        )
    );
}

#[test]
fn clone_uses_default_layout_for_unmatched_github_repos() {
    // Verifies: Unmatched repositories stay globally discoverable under the default root.
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let expected_destination = workspace
        .path()
        .join("src/github.com/example-owner/example-repo");
    let services = FakeServices {
        expected_clone: Some((
            "git@github.com:example-owner/example-repo.git".to_owned(),
            expected_destination.clone(),
        )),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        ["jx", "clone", "example-owner/example-repo"],
        &environment,
        &services,
    )
    .expect("clone succeeds");

    assert_eq!(
        result.stdout,
        format!(
            "Cloned {} to ~/src/github.com/example-owner/example-repo\n",
            osc8_link(
                "https://github.com/example-owner/example-repo",
                "git@github.com:example-owner/example-repo.git"
            )
        )
    );
}

#[test]
fn clone_accepts_host_owner_repo_form() {
    // Verifies: Explicit host input still uses the matching source and layout rules.
    let workspace = TestWorkspace::new();
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[[layout.rules]]
source = "github"
owner = "example-owner"
root = "~/work"
path = "{repo}"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let expected_destination = workspace.path().join("work/example-repo");
    let services = FakeServices {
        expected_clone: Some((
            "git@github.com:example-owner/example-repo.git".to_owned(),
            expected_destination.clone(),
        )),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        ["jx", "clone", "github.com/example-owner/example-repo"],
        &environment,
        &services,
    )
    .expect("clone succeeds");

    assert_eq!(
        result.stdout,
        format!(
            "Cloned {} to ~/work/example-repo\n",
            osc8_link(
                "https://github.com/example-owner/example-repo",
                "git@github.com:example-owner/example-repo.git"
            )
        )
    );
}

#[test]
fn clone_uses_configured_clone_url_format() {
    // Verifies: Source config owns generated clone URL shape for shorthand inputs.
    let workspace = TestWorkspace::new();
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[[layout.sources]]
name = "github"
provider = "github"
host = "github.com"
clone_url = "https"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let expected_destination = workspace
        .path()
        .join("src/github.com/example-owner/example-repo");
    let services = FakeServices {
        expected_clone: Some((
            "https://github.com/example-owner/example-repo.git".to_owned(),
            expected_destination.clone(),
        )),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        ["jx", "clone", "example-owner/example-repo"],
        &environment,
        &services,
    )
    .expect("clone succeeds");

    assert_eq!(
        result.stdout,
        format!(
            "Cloned {} to ~/src/github.com/example-owner/example-repo\n",
            osc8_link(
                "https://github.com/example-owner/example-repo",
                "https://github.com/example-owner/example-repo.git"
            )
        )
    );
}

#[test]
fn clone_preserves_explicit_url_but_uses_layout_destination() {
    // Verifies: Explicit URLs decide clone transport while normalized identity decides placement.
    let workspace = TestWorkspace::new();
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[[layout.rules]]
source = "github"
owner = "example-owner"
root = "~/work"
path = "{repo}"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let expected_destination = workspace.path().join("work/example-repo");
    let services = FakeServices {
        expected_clone: Some((
            "https://github.com/example-owner/example-repo.git".to_owned(),
            expected_destination.clone(),
        )),
        ..FakeServices::default()
    };

    let result = run_with_args_and_services(
        [
            "jx",
            "clone",
            "https://github.com/example-owner/example-repo.git",
        ],
        &environment,
        &services,
    )
    .expect("clone succeeds");

    assert_eq!(
        result.stdout,
        format!(
            "Cloned {} to ~/work/example-repo\n",
            osc8_link(
                "https://github.com/example-owner/example-repo",
                "https://github.com/example-owner/example-repo.git"
            )
        )
    );
}

#[test]
fn clone_resolves_explicit_nested_gitlab_urls_without_a_layout_source() {
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    for remote in [
        "https://gitlab.com/example/platform/service.git",
        "git@gitlab.com:example/platform/service.git",
    ] {
        let services = FakeServices {
            expected_clone: Some((
                remote.to_owned(),
                workspace
                    .path()
                    .join("src/gitlab.com/example/platform/service"),
            )),
            ..FakeServices::default()
        };
        let result = run_with_args_and_services(["jx", "clone", remote], &environment, &services)
            .expect("explicit GitLab clone resolves");
        assert!(result
            .stdout
            .contains("~/src/gitlab.com/example/platform/service"));
    }
}

#[test]
fn clone_preserves_gitlab_subgroup_paths() {
    let workspace = TestWorkspace::new_uninitialized_under("gitlab-work");
    workspace.write_home_file(".config/jx/config.toml", GITLAB_LAYOUT_CONFIG);
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    for (input, repo) in [
        ("app-api", "app-api"),
        (
            "gitlab:example/platform/tools/service",
            "platform/tools/service",
        ),
        (
            "gitlab.com/example/platform/tools/service",
            "platform/tools/service",
        ),
        (
            "git@gitlab.com:example/platform/tools/service.git",
            "platform/tools/service",
        ),
    ] {
        let remote_url = format!("git@gitlab.com:example/{repo}.git");
        let services = FakeServices {
            expected_clone: Some((remote_url.clone(), workspace.path().join(repo))),
            ..FakeServices::default()
        };
        let result = run_with_args_and_services(["jx", "clone", input], &environment, &services)
            .expect("GitLab clone resolves");

        assert_eq!(
            result.stdout,
            format!(
                "Cloned {} to ~/gitlab-work/{repo}\n",
                osc8_link(&format!("https://gitlab.com/example/{repo}"), &remote_url)
            ),
        );
    }
}

#[test]
fn clone_routes_unqualified_paths_by_layout_rule_before_defaulting_to_github() {
    let workspace = TestWorkspace::new_uninitialized_under("");
    workspace.write_home_file(".config/jx/00-gitlab.toml", GITLAB_LAYOUT_CONFIG);
    workspace.write_home_file(
        ".config/jx/10-rules.toml",
        r#"
[[layout.rules]]
source = "github"
owner = "solodov"
root = "~/projects"
path = "{repo}"

[[layout.rules]]
source = "gitlab"
owner = "example"
repo = "app-api"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());

    for (slug, host, destination) in [
        ("example/app-api", "gitlab.com", "gitlab-work/app-api"),
        (
            "example/platform/service",
            "gitlab.com",
            "gitlab-work/platform/service",
        ),
        ("solodov/foo-bar", "github.com", "projects/foo-bar"),
        (
            "unconfigured/tool",
            "github.com",
            "src/github.com/unconfigured/tool",
        ),
    ] {
        let remote_url = format!("git@{host}:{slug}.git");
        let services = FakeServices {
            expected_clone: Some((remote_url.clone(), workspace.home.join(destination))),
            ..FakeServices::default()
        };
        let result = run_with_args_and_services(["jx", "clone", slug], &environment, &services)
            .expect("unqualified clone resolves");

        assert_eq!(
            result.stdout,
            format!(
                "Cloned {} to ~/{destination}\n",
                osc8_link(&format!("https://{host}/{slug}"), &remote_url)
            )
        );
    }
}

#[test]
fn clone_requires_an_explicit_source_when_rules_match_more_than_one() {
    let workspace = TestWorkspace::new_uninitialized_under("");
    workspace.write_home_file(".config/jx/00-gitlab.toml", GITLAB_LAYOUT_CONFIG);
    workspace.write_home_file(
        ".config/jx/10-github.toml",
        r#"
[[layout.rules]]
source = "github"
owner = "example"
repo = "overlap"
root = "~/github-work"
path = "{repo}"
"#,
    );
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let services = FakeServices {
        expected_clone: Some((
            "git@github.com:example/overlap.git".to_owned(),
            workspace.home.join("github-work/overlap"),
        )),
        ..FakeServices::default()
    };

    let error =
        run_with_args_and_services(["jx", "clone", "example/overlap"], &environment, &services)
            .expect_err("two matching sources require disambiguation");
    assert!(matches!(
        error,
        CommandError::Repository(RepositoryError::AmbiguousLayoutRepository { repository, sources })
            if repository == "example/overlap" && sources == ["github", "gitlab"]
    ));
    run_with_args_and_services(
        ["jx", "clone", "github:example/overlap"],
        &environment,
        &services,
    )
    .expect("explicit source resolves the overlap");
}

#[test]
fn clone_rejects_invalid_gitlab_subgroups_and_nested_github_repos() {
    let workspace = TestWorkspace::new_uninitialized_under("");
    workspace.write_home_file(".config/jx/config.toml", GITLAB_LAYOUT_CONFIG);
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let services = FakeServices::default();

    for input in [
        "gitlab:example/../service",
        "gitlab:example/platform//service",
        "https://github.com/example/platform/service",
    ] {
        let error = run_with_args_and_services(["jx", "clone", input], &environment, &services)
            .expect_err("invalid clone repository");
        assert!(matches!(
            error,
            CommandError::Repository(RepositoryError::InvalidCloneRepository { .. })
        ));
    }
}

#[test]
fn clone_locate_prints_existing_layout_checkout_path_for_url() {
    // Verifies: Locate parses URL inputs like clone but only reports existing layout checkouts.
    let workspace = TestWorkspace::new();
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[[layout.rules]]
source = "github"
owner = "example-owner"
root = "~/work"
path = "{repo}"
"#,
    );
    let expected_destination = workspace.path().join("work/example-repo");
    create_jj_workspace_marker(&expected_destination);
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let services = FakeServices::default();

    let result = run_with_args_and_services(
        [
            "jx",
            "clone",
            "--locate",
            "https://github.com/example-owner/example-repo.git",
        ],
        &environment,
        &services,
    )
    .expect("clone locate succeeds");

    assert_eq!(
        result.stdout,
        format!("{}\n", expected_destination.display())
    );
}

#[test]
fn clone_locate_fails_when_layout_checkout_is_missing() {
    // Verifies: Locate is layout-only and does not treat absent destinations as cloned repos.
    let workspace = TestWorkspace::new();
    workspace.write_file(
        ".config/jx/config.toml",
        r#"
[[layout.rules]]
source = "github"
owner = "example-owner"
root = "~/work"
path = "{repo}"
"#,
    );
    let expected_destination = workspace.path().join("work/example-repo");
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let services = FakeServices::default();

    let error = run_with_args_and_services(
        ["jx", "clone", "--locate", "example-owner/example-repo"],
        &environment,
        &services,
    )
    .expect_err("missing checkout is rejected");

    assert!(matches!(
        error,
        CommandError::Repository(RepositoryError::LayoutCloneNotFound { path, .. })
            if path == expected_destination
    ));
}
