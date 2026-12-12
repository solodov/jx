use super::*;
use std::collections::BTreeMap;

#[test]
fn member_lookup_uses_the_full_project_and_includes_inherited_members() {
    let url = project_member_search_url("group/subgroup/app", "alice.bot", 2);
    assert_eq!(
        url.path(),
        "/api/v4/projects/group%2Fsubgroup%2Fapp/members/all"
    );
    let query = url.query_pairs().collect::<BTreeMap<_, _>>();
    assert_eq!(query["query"], "alice.bot");
    assert_eq!(query["page"], "2");
    assert_eq!(query["per_page"], "100");
}

#[test]
fn member_search_does_not_confuse_partial_names_with_a_username() {
    let members: Vec<GitLabReviewer> = serde_json::from_value(serde_json::json!([
        {"id": 1, "username": "alice-other", "name": "Alice"},
        {"id": 2, "username": "alice", "name": "Alice Example"}
    ]))
    .unwrap();
    assert_eq!(exact_username(members.clone(), "ALICE").unwrap().id, 2);
    assert!(exact_username(members, "ali").is_none());
}
