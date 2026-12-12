use super::*;

/// The local stack supplies saved parents; open requests supply their target branch as a candidate.
pub(crate) struct StackOrderFacts<'a> {
    pub(crate) branch: &'a str,
    pub(crate) parent_branch: Option<&'a str>,
    pub(crate) number: Option<u64>,
    pub(crate) same_repository: bool,
    pub(crate) draft: bool,
    pub(crate) title: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OrderedStackRequest<T> {
    pub(crate) value: T,
    pub(crate) depth: usize,
    pub(crate) parent: Option<u64>,
}

/// Groups unambiguous same-repository parents and orders the oldest stacks first.
pub(crate) fn order_stack_requests<T>(
    rows: Vec<T>,
    facts: impl Fn(&T) -> StackOrderFacts<'_>,
) -> Vec<OrderedStackRequest<T>> {
    let mut by_branch = BTreeMap::new();
    let info = rows.iter().map(facts).collect::<Vec<_>>();
    for (index, row) in info
        .iter()
        .enumerate()
        .filter(|(_, row)| row.same_repository)
    {
        by_branch
            .entry(row.branch)
            .and_modify(|parent| *parent = None)
            .or_insert(Some(index));
    }
    let mut roots = Vec::new();
    let mut children = vec![Vec::new(); rows.len()];
    for (index, row) in info.iter().enumerate() {
        let parent = row
            .parent_branch
            .filter(|branch| row.same_repository && *branch != row.branch)
            .and_then(|branch| by_branch.get(branch).copied().flatten());
        if let Some(parent) = parent {
            children[parent].push(index);
        } else {
            roots.push(index);
        }
    }
    let number = |index: usize| info[index].number.unwrap_or(u64::MAX);
    let row_key = |index: usize| {
        (
            info[index].draft,
            number(index),
            info[index].title,
            info[index].branch,
        )
    };
    for siblings in &mut children {
        siblings.sort_by_key(|&index| row_key(index));
    }
    // Each rooted component is a tree. Cycles are disconnected from these roots.
    roots.sort_by_cached_key(|&root| {
        let mut age = number(root);
        let mut pending = vec![root];
        while let Some(index) = pending.pop() {
            age = age.min(number(index));
            pending.extend(children[index].iter().copied());
        }
        (age, info[root].title, info[root].branch)
    });

    let mut order = Vec::with_capacity(rows.len());
    let mut visited = vec![false; rows.len()];
    let mut append = |root| {
        let mut pending: Vec<(usize, usize, Option<u64>)> = vec![(root, 0, None)];
        while let Some((index, depth, parent)) = pending.pop() {
            if std::mem::replace(&mut visited[index], true) {
                continue;
            }
            order.push((index, depth, parent));
            pending.extend(
                children[index]
                    .iter()
                    .rev()
                    .map(|&child| (child, depth + 1, info[index].number)),
            );
        }
    };
    for root in roots {
        append(root);
    }
    // Broken or cyclic parent links must never make a row disappear.
    let mut remaining = (0..rows.len()).collect::<Vec<_>>();
    remaining.sort_by_key(|&index| row_key(index));
    for root in remaining {
        append(root);
    }
    let mut rows = rows.into_iter().map(Some).collect::<Vec<_>>();
    order
        .into_iter()
        .map(|(index, depth, parent)| OrderedStackRequest {
            value: rows[index]
                .take()
                .expect("stack order visits each row once"),
            depth,
            parent,
        })
        .collect()
}

#[cfg(test)]
#[path = "tests/stack_requests.rs"]
mod tests;
