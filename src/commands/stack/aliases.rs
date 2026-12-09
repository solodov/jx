use super::*;

/// Loads transient local aliases only for human stack-status output.
pub(super) fn load_status_aliases(
    services: &dyn CommandServices,
    workspace_root: &Path,
    report: &PullRequestStackStatusReport,
    format: StackStatusFormat,
) -> Result<BTreeMap<String, String>, JjError> {
    load_bookmark_aliases(
        services,
        workspace_root,
        report
            .snapshot
            .nodes
            .iter()
            .map(|node| node.branch.as_str()),
        format,
    )
}

fn load_bookmark_aliases<'a>(
    services: &dyn CommandServices,
    workspace_root: &Path,
    branches: impl Iterator<Item = &'a str>,
    format: StackStatusFormat,
) -> Result<BTreeMap<String, String>, JjError> {
    if format != StackStatusFormat::Human {
        return Ok(BTreeMap::new());
    }
    let bookmarks = branches.map(str::to_owned).collect::<Vec<_>>();
    if bookmarks.is_empty() {
        return Ok(BTreeMap::new());
    }
    services.local_bookmark_change_aliases(workspace_root, &bookmarks)
}

/// Attaches aliases using each repository's own jj workspace and preserves scoped failures.
pub(super) fn load_global_status_aliases(
    services: &dyn CommandServices,
    entries: &mut [GlobalStackStatusEntry],
    format: StackStatusFormat,
) {
    for entry in entries {
        let Ok(report) = &entry.result else {
            continue;
        };
        let aliases = match report {
            StackStatusReport::Survey(_) => continue,
            StackStatusReport::GitHub(report) => {
                load_status_aliases(services, &entry.root, report, format)
            }
            StackStatusReport::GitLab(report) => load_bookmark_aliases(
                services,
                &entry.root,
                report.rows.iter().map(|row| row.branch.as_str()),
                format,
            ),
        };
        match aliases {
            Ok(aliases) => entry.local_aliases = aliases,
            Err(error) => entry.result = Err(error.to_string()),
        }
    }
}
