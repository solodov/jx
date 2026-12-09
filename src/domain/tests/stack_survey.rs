use super::*;

#[test]
fn groups_requests_across_authors_and_keeps_forks_and_ambiguous_heads_separate() {
    let rows = order_survey_rows(vec![
        row(4, "child", "topic", true, "bob"),
        row(2, "topic", "main", false, "carol"),
        row(1, "topic", "main", true, "alice"),
        row(3, "fork-child", "topic", false, "dana"),
        row(7, "ambiguous-child", "duplicate", true, "alice"),
        row(5, "duplicate", "main", true, "alice"),
        row(6, "duplicate", "other", true, "bob"),
    ]);
    assert_eq!(
        rows.iter()
            .map(|row| (row.number, row.parent, row.depth))
            .collect::<Vec<_>>(),
        [
            (1, None, 0),
            (4, Some(1), 1),
            (2, None, 0),
            (3, None, 0),
            (5, None, 0),
            (6, None, 0),
            (7, None, 0)
        ],
    );
}

#[test]
fn cyclic_targets_do_not_hide_or_repeat_requests() {
    let rows = order_survey_rows(vec![
        row(1, "a", "b", true, "alice"),
        row(2, "b", "a", true, "bob"),
    ]);
    assert_eq!(
        rows.iter()
            .map(|row| (row.number, row.parent))
            .collect::<Vec<_>>(),
        [(1, None), (2, Some(1))]
    );
}

fn row(
    number: u64,
    branch: &str,
    target_branch: &str,
    same_repository: bool,
    author: &str,
) -> StackSurveyRow {
    StackSurveyRow {
        number,
        title: String::new(),
        author: Some(author.to_owned()),
        author_display_name: None,
        branch: branch.to_owned(),
        target_branch: target_branch.to_owned(),
        url: String::new(),
        same_repository,
        draft: false,
        check_status: None,
        review_status: None,
        merge_status: None,
        parent: None,
        depth: 0,
    }
}
