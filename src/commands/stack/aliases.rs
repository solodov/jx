use super::*;

/// Resolves aliases for local stack context only, using the checkout that owns the rows.
pub(super) fn load_entry_aliases(
    services: &dyn CommandServices,
    entry: &mut GlobalStackStatusEntry,
    workspace_root: &Path,
    format: StackStatusFormat,
) -> Result<(), JjError> {
    let Ok(report) = &entry.result else {
        return Ok(());
    };
    if format != StackStatusFormat::Human || report.scope != StackStatusScope::Mine {
        return Ok(());
    }
    let bookmarks = report
        .rows
        .iter()
        .map(|row| row.value.branch.clone())
        .collect::<Vec<_>>();
    if !bookmarks.is_empty() {
        entry.local_aliases = services.local_bookmark_change_aliases(workspace_root, &bookmarks)?;
    }
    Ok(())
}

/// Preserves failures in their own repository section.
pub(super) fn load_global_status_aliases(
    services: &dyn CommandServices,
    entries: &mut [GlobalStackStatusEntry],
    format: StackStatusFormat,
) {
    for entry in entries {
        let workspace_root = entry.root.clone();
        if let Err(error) = load_entry_aliases(services, entry, &workspace_root, format) {
            entry.result = Err(error.to_string());
        }
    }
}
