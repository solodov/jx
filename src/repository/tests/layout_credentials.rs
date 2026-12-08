use super::*;

#[test]
fn global_sources_bind_distinct_variables_to_their_normalized_hosts() {
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    workspace.write_file(
        ".config/jx/config.toml",
        &format!(
            "{}{}",
            source("work", "GitLab.Company.Test.", Some("WORK_TOKEN")),
            source("side", "gitlab.side.test", Some("SIDE_TOKEN")),
        ),
    );
    let config = WorkflowConfig::discover_global(&environment).unwrap();
    let (matched, identity) = config
        .layout
        .gitlab_source_for_remote("git@gitlab.company.test:platform/backend/api.git")
        .unwrap()
        .unwrap();
    assert_eq!(matched.host, "gitlab.company.test");
    assert_eq!(matched.token_env.as_deref(), Some("WORK_TOKEN"));
    assert_eq!(identity.slug(), "platform/backend/api");
    assert_eq!(
        config.layout.sources["side"].token_env.as_deref(),
        Some("SIDE_TOKEN")
    );
    assert!(config
        .layout
        .gitlab_source_for_remote("https://unconfigured.test/team/api.git")
        .unwrap()
        .is_none());
}

#[test]
fn one_token_variable_cannot_be_bound_to_different_hosts() {
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    workspace.write_file(
        ".config/jx/config.toml",
        &source("work", "gitlab.company.test", Some("WORK_TOKEN")),
    );
    workspace.write_file(
        ".config/jx/second.toml",
        &source("side", "gitlab.side.test", Some("WORK_TOKEN")),
    );
    let error = WorkflowConfig::discover_global(&environment)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("cannot be shared") && error.contains("WORK_TOKEN"),
        "{error}"
    );
}

#[test]
fn a_workspace_source_cannot_rebind_or_inherit_a_global_token() {
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    workspace.write_file(
        ".config/jx/config.toml",
        &source("work", "gitlab.company.test", Some("WORK_TOKEN")),
    );
    workspace.write_file(
        ".jx/config.toml",
        &source("work", "gitlab.other.test", Some("WORK_TOKEN")),
    );
    let error = WorkflowConfig::discover_for_uninitialized(&environment)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("only allowed in user-global config"),
        "{error}"
    );

    workspace.write_file(
        ".jx/config.toml",
        &source("work", "gitlab.other.test", None),
    );
    let config = WorkflowConfig::discover_for_uninitialized(&environment).unwrap();
    let replaced = &config.layout.sources["work"];
    assert_eq!(replaced.host, "gitlab.other.test");
    assert_eq!(replaced.token_env, None);
}

#[test]
fn token_binding_must_be_a_gitlab_specific_variable_name() {
    let workspace = TestWorkspace::new();
    let environment = RuntimeEnvironment::new(workspace.path(), workspace.home_environment());
    for (variable, reason) in [
        ("7invalid", "must be an environment variable name"),
        ("GH_TOKEN", "cannot reuse a GitHub token variable"),
    ] {
        workspace.write_file(
            ".config/jx/config.toml",
            &source("work", "gitlab.company.test", Some(variable)),
        );
        let error = WorkflowConfig::discover_global(&environment)
            .unwrap_err()
            .to_string();
        assert!(error.contains(reason), "{error}");
    }
    workspace.write_file(
        ".config/jx/config.toml",
        &source("work", "github.com", Some("WORK_TOKEN")).replace("gitlab", "github"),
    );
    let error = WorkflowConfig::discover_global(&environment)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("only supported on GitLab sources"),
        "{error}"
    );
}

fn source(name: &str, host: &str, token_env: Option<&str>) -> String {
    let mut contents = format!("\n[[layout.sources]]\nname = {name:?}\nprovider = \"gitlab\"\nhost = {host:?}\nclone_url = \"ssh\"\n");
    if let Some(variable) = token_env {
        contents.push_str(&format!("token_env = {variable:?}\n"));
    }
    contents
}
