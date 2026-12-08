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

const GITLAB_LAYOUT: &str = r#"
[[layout.sources]]
name = "work"
provider = "gitlab"
host = "gitlab.company.test"
clone_url = "ssh"
"#;

#[test]
fn clone_gitlab_sources_preserve_nested_namespaces_and_transport() {
    let workspace = TestWorkspace::new_uninitialized_under("projects");
    workspace.write_home_file(".config/jx/config.toml", GITLAB_LAYOUT);
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let relative = "src/gitlab.company.test/platform/backend/api";
    let destination = workspace.home.join(relative);
    let canonical_ssh = "git@gitlab.company.test:platform/backend/api.git";
    let https = "https://gitlab.company.test/platform/backend/api.git";
    let ssh_url = "ssh://git@gitlab.company.test/platform/backend/api.git";
    for (input, remote) in [
        ("work:platform/backend/api", canonical_ssh),
        ("gitlab.company.test/platform/backend/api", canonical_ssh),
        (canonical_ssh, canonical_ssh),
        (https, https),
        (ssh_url, ssh_url),
    ] {
        let services = FakeServices {
            expected_clone: Some((remote.to_owned(), destination.clone())),
            ..FakeServices::default()
        };
        let output = run_with_args_and_services(["jx", "clone", input], &environment, &services)
            .expect("clone of GitLab project is dispatched to the Git transport");
        assert_eq!(
            output.stdout,
            format!(
                "Cloned {} to ~/{relative}\n",
                osc8_link("https://gitlab.company.test/platform/backend/api", remote),
            ),
        );
    }

    create_jj_workspace_marker(&destination);
    let services = FakeServices::default();
    let located = run_with_args_and_services(
        ["jx", "clone", "--locate", "work:platform/backend/api"],
        &environment,
        &services,
    )
    .expect("locate nested checkout");
    assert_eq!(located.stdout, format!("{}\n", destination.display()));
    let located_from_namespace = run_with_args_and_services(
        ["jx", "clone", "--locate", "api"],
        &environment.with_current_dir(destination.parent().unwrap()),
        &services,
    )
    .expect("locate using the current namespace");
    assert_eq!(located_from_namespace.stdout, located.stdout);
}

#[test]
fn gitlab_subgroups_round_trip_through_layout_discovery_and_selectors() {
    let workspace = TestWorkspace::new_uninitialized_under("projects");
    workspace.write_home_file(".config/jx/config.toml", GITLAB_LAYOUT);
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let platform = workspace
        .home
        .join("src/gitlab.company.test/platform/backend/api");
    let product = workspace
        .home
        .join("src/gitlab.company.test/product/backend/api");
    let github = workspace.home.join("src/github.com/personal/api");
    let managed = workspace
        .home
        .join("src/.work/gitlab.company.test/platform/backend/api/fix");
    for root in [&platform, &product, &github, &managed] {
        create_jj_workspace_marker(root);
    }

    let config = WorkflowConfig::discover_global(&environment).unwrap();
    let identity = config
        .layout
        .identity_for_workspace_root(&managed, &environment)
        .unwrap();
    assert_eq!(identity.summary(), "work:platform/backend/api");
    assert_eq!(
        config
            .layout
            .project_destination(&identity, &environment)
            .unwrap(),
        platform
    );

    let repositories = global_work_repositories(&config, &environment).unwrap();
    assert_eq!(repositories.len(), 3);
    assert_eq!(
        resolve_work_repository(&repositories, "platform/backend/api")
            .unwrap()
            .root,
        platform
    );
    let matches = filter_work_repositories(
        &repositories,
        &["gitlab.company.test/product/backend/*".to_owned()],
    )
    .unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].root, product);
}

#[test]
fn gitlab_source_rejects_invalid_namespace_segments() {
    let workspace = TestWorkspace::new_uninitialized_under("projects");
    workspace.write_home_file(".config/jx/config.toml", GITLAB_LAYOUT);
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    let config = WorkflowConfig::discover_global(&environment).unwrap();
    for input in [
        "work:platform/../backend/api",
        "work:platform//backend/api",
        "https://gitlab.company.test/platform/%2e%2e/api.git",
        "https://github.com/platform/backend/api.git",
        "https://unconfigured.company.test/platform/backend/api.git",
    ] {
        assert!(
            config.layout.clone_plan(input, None, &environment).is_err(),
            "{input}"
        );
    }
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
