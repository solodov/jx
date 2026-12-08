use super::*;
use crate::gitlab::test_support::{mr, project, viewer, Server, PROJECT, VIEWER};
use crate::repository::{CloneUrlFormat, ForgeInstance};
use serde_json::json;

#[test]
fn sdk_routes_nested_projects_and_merge_request_operations() {
    let branch = "jx/lower";
    let server = Server::json(vec![
        project(),
        viewer(),
        json!([]),
        mr(9, branch, "main"),
        mr(9, branch, "main"),
        mr(9, branch, "jx/root"),
    ]);
    let client = GitLabClient::for_test(server.address);
    assert_eq!(client.project_id(&repository()).unwrap(), PROJECT);
    assert_eq!(client.viewer_id().unwrap(), VIEWER);
    assert!(client.find_open(PROJECT, branch).unwrap().is_none());
    assert_eq!(
        client
            .create(PROJECT, branch, "main", "Title", "Body")
            .unwrap()
            .iid,
        9
    );
    assert_eq!(client.get(PROJECT, 9).unwrap().target_branch, "main");
    assert_eq!(
        client
            .retarget(PROJECT, 9, "jx/root")
            .unwrap()
            .target_branch,
        "jx/root"
    );

    let requests = server.finish();
    assert_eq!(
        request_line(&requests[0]),
        ("GET", "/api/v4/projects/platform%2Fbackend%2Fapi")
    );
    assert_eq!(request_line(&requests[1]), ("GET", "/api/v4/user"));
    assert!(requests[2].contains("source_branch=jx%2Flower"));
    assert!(requests[2].contains("state=opened"));
    assert!(requests[2].contains("scope=all"));
    assert_eq!(
        request_line(&requests[3]),
        ("POST", "/api/v4/projects/42/merge_requests")
    );
    assert!(requests[3].contains("source_branch=jx%2Flower"));
    assert_eq!(
        request_line(&requests[4]),
        ("GET", "/api/v4/projects/42/merge_requests/9")
    );
    assert_eq!(
        request_line(&requests[5]),
        ("PUT", "/api/v4/projects/42/merge_requests/9")
    );
    assert!(
        requests[5].ends_with("target_branch=jx%2Froot"),
        "{}",
        requests[5]
    );
    assert!(requests
        .iter()
        .all(|request| request.contains("private-token: test-token")));
}

#[test]
fn redirects_are_not_followed_and_failure_bodies_are_not_reported() {
    let server = Server::start(vec!["HTTP/1.1 301 Moved Permanently\r\nLocation: http://unapproved.test/api/v4/moved\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_owned(),
        "HTTP/1.1 403 Forbidden\r\nContent-Length: 17\r\nConnection: close\r\n\r\nprivate error log".to_owned()]);
    let client = GitLabClient::for_test(server.address);
    let redirect = client.get(PROJECT, 4).unwrap_err().to_string();
    assert!(
        redirect.contains("301") && !redirect.contains("unapproved.test"),
        "{redirect}"
    );
    let forbidden = client.get(PROJECT, 4).unwrap_err().to_string();
    assert!(
        forbidden.contains("403") && !forbidden.contains("private error log"),
        "{forbidden}"
    );
    assert_eq!(server.finish().len(), 2);
}

#[test]
fn uses_the_selected_sources_token_variable_without_a_host_environment_variable() {
    let environment =
        RuntimeEnvironment::new("/", [("WORK_GITLAB_TOKEN".to_owned(), "secret".to_owned())]);
    let mut source = LayoutSourceConfig {
        name: "work".to_owned(),
        provider: LayoutProvider::GitLab,
        host: "gitlab.company.test".to_owned(),
        clone_url: CloneUrlFormat::Ssh,
        token_env: Some("WORK_GITLAB_TOKEN".to_owned()),
    };
    assert!(GitLabClient::for_source(&source, &environment).is_ok());
    source.token_env = Some("OTHER_GITLAB_TOKEN".to_owned());
    let error = GitLabClient::for_source(&source, &environment)
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("OTHER_GITLAB_TOKEN") && !error.contains("secret"),
        "{error}"
    );
    source.token_env = None;
    let error = GitLabClient::for_source(&source, &environment)
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("Configure `token_env`") && !error.contains("secret"),
        "{error}"
    );
}

fn request_line(request: &str) -> (&str, &str) {
    let mut words = request.lines().next().unwrap().split_whitespace();
    let method = words.next().unwrap();
    let path = words.next().unwrap().split('?').next().unwrap();
    (method, path)
}

fn repository() -> ForgeRepository {
    ForgeRepository {
        instance: ForgeInstance {
            provider: LayoutProvider::GitLab,
            host: "gitlab.company.test".to_owned(),
        },
        namespace: "platform/backend".to_owned(),
        name: "api".to_owned(),
    }
}
