use super::*;

/// Live review stacks in one repository, independent of the local stack cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StackSurveyReport {
    pub(crate) provider: &'static str,
    pub(crate) repository: String,
    pub(crate) url: String,
    pub(crate) rows: Vec<StackSurveyRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StackSurveyRow {
    pub(crate) number: u64,
    pub(crate) title: String,
    pub(crate) author: Option<String>,
    #[serde(skip)]
    pub(crate) author_display_name: Option<String>,
    pub(crate) branch: String,
    pub(crate) target_branch: String,
    pub(crate) url: String,
    pub(crate) same_repository: bool,
    pub(crate) draft: bool,
    pub(crate) check_status: Option<String>,
    pub(crate) review_status: Option<String>,
    pub(crate) merge_status: Option<String>,
    pub(crate) parent: Option<u64>,
    pub(crate) depth: usize,
}

/// Orders open requests by stack, linking only unambiguous branches in the target repository.
pub(crate) fn order_survey_rows(requests: Vec<StackSurveyRow>) -> Vec<StackSurveyRow> {
    let mut rows = requests
        .into_iter()
        .map(|row| (row.number, row))
        .collect::<BTreeMap<_, _>>();
    let mut by_branch = BTreeMap::new();
    for row in rows.values().filter(|row| row.same_repository) {
        by_branch
            .entry(row.branch.as_str())
            .and_modify(|number| *number = None)
            .or_insert(Some(row.number));
    }

    let mut children = BTreeMap::<Option<u64>, Vec<u64>>::new();
    for row in rows.values() {
        let parent = (row.same_repository && row.branch != row.target_branch)
            .then(|| by_branch.get(row.target_branch.as_str()).copied().flatten())
            .flatten();
        children.entry(parent).or_default().push(row.number);
    }
    let mut ordered = Vec::new();
    for root in children.remove(&None).unwrap_or_default() {
        append_survey_stack(root, &children, &mut rows, &mut ordered);
    }
    // Malformed or cyclic branch relationships must not hide requests.
    while let Some((&root, _)) = rows.first_key_value() {
        append_survey_stack(root, &children, &mut rows, &mut ordered);
    }
    ordered
}

fn append_survey_stack(
    root: u64,
    children: &BTreeMap<Option<u64>, Vec<u64>>,
    remaining: &mut BTreeMap<u64, StackSurveyRow>,
    ordered: &mut Vec<StackSurveyRow>,
) {
    let mut pending = vec![(root, None, 0)];
    while let Some((number, parent, depth)) = pending.pop() {
        let Some(mut row) = remaining.remove(&number) else {
            continue;
        };
        row.depth = depth;
        row.parent = parent;
        ordered.push(row);
        if let Some(children) = children.get(&Some(number)) {
            pending.extend(
                children
                    .iter()
                    .rev()
                    .map(|&child| (child, Some(number), depth + 1)),
            );
        }
    }
}

#[cfg(test)]
#[path = "tests/stack_survey.rs"]
mod tests;
