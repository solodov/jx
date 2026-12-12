use super::*;

fn order(
    rows: Vec<StackOrderFacts<'static>>,
) -> Vec<OrderedStackRequest<StackOrderFacts<'static>>> {
    order_stack_requests(rows, |row| StackOrderFacts { ..*row })
}

#[test]
fn groups_requests_across_authors_and_keeps_forks_and_ambiguous_heads_separate() {
    let rows = order(vec![
        row(4, "child", "topic", true),
        row(2, "topic", "main", false),
        row(1, "topic", "main", true),
        row(3, "fork-child", "topic", false),
        row(7, "ambiguous-child", "duplicate", true),
        row(5, "duplicate", "main", true),
        row(6, "duplicate", "other", true),
    ]);
    assert_eq!(
        rows.iter()
            .map(|row| (row.value.number.unwrap(), row.parent, row.depth))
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
    let rows = order(vec![row(1, "a", "b", true), row(2, "b", "a", true)]);
    assert_eq!(
        rows.iter()
            .map(|row| (row.value.number.unwrap(), row.parent))
            .collect::<Vec<_>>(),
        [(1, None), (2, Some(1))]
    );
}

fn row(
    number: u64,
    branch: &'static str,
    target_branch: &'static str,
    same_repository: bool,
) -> StackOrderFacts<'static> {
    StackOrderFacts {
        number: Some(number),
        title: "",
        branch,
        parent_branch: Some(target_branch),
        same_repository,
        draft: false,
    }
}
