use super::*;

#[test]
fn status_paths_encode_nested_projects_and_branch_names() {
    let project = "group/team/app";
    let branch = repository_url(project, &["branches", "release/v1"]);
    assert_eq!(
        branch.as_str(),
        "https://gitlab.com/api/v4/projects/group%2Fteam%2Fapp/repository/branches/release%2Fv1"
    );
    let compare = comparison_url(project, "cached-oid", "live-oid");
    assert_eq!(compare.as_str(), "https://gitlab.com/api/v4/projects/group%2Fteam%2Fapp/repository/compare?from=cached-oid&to=live-oid&straight=true");
}

#[test]
fn compare_counts_commits_even_when_the_file_diff_timed_out() {
    let result: CommitRange = serde_json::from_value(serde_json::json!({
        "compare_timeout": true,
        "commits": [{"id": "one"}, {"id": "two"}],
        "diffs": []
    }))
    .unwrap();
    assert_eq!(result.commits.len(), 2);
    assert!(
        serde_json::from_value::<CommitRange>(serde_json::json!({"message": "Not found"})).is_err()
    );
}
