use super::*;
use crate::repository::{pull_request_store_file, PrActionKey};
use rusqlite::{params, Connection, OpenFlags};
use std::borrow::Cow;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS dismissed_stack_requests (
    host TEXT NOT NULL, slug TEXT NOT NULL, number TEXT NOT NULL,
    PRIMARY KEY (host, slug, number)
)";

/// Persists visibility independently of the request's saved stack ancestry and review inbox.
pub(super) fn set(
    environment: &RuntimeEnvironment,
    key: &PrActionKey,
    dismiss: bool,
) -> Result<(), CommandError> {
    let path = path(environment)?;
    if !dismiss && !path.try_exists()? {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().expect("stack dismissal state directory"))?;
    let connection = Connection::open(path).map_err(store_error)?;
    connection.execute(TABLE, []).map_err(store_error)?;
    let sql = if dismiss {
        "INSERT OR IGNORE INTO dismissed_stack_requests VALUES (?1, ?2, ?3)"
    } else {
        "DELETE FROM dismissed_stack_requests WHERE host = ?1 AND slug = ?2 AND number = ?3"
    };
    connection
        .execute(
            sql,
            params![
                key.repository.host,
                slug(&key.repository),
                key.number.to_string()
            ],
        )
        .map_err(store_error)?;
    Ok(())
}

/// Lists the request identities hidden locally, regardless of their current live status.
pub(super) fn list(environment: &RuntimeEnvironment) -> Result<CommandResult, CommandError> {
    let keys = load(environment)?;
    Ok(CommandResult::success(
        keys.into_iter()
            .map(|(host, slug, number)| {
                format!("{}\n", RequestRepository { host, slug }.request_url(number))
            })
            .collect(),
    ))
}

/// Hides dismissed closed or merged rows and keeps their descendants connected.
pub(super) fn view<'a>(
    environment: &RuntimeEnvironment,
    entries: &'a [GlobalStackStatusEntry],
) -> Result<Cow<'a, [GlobalStackStatusEntry]>, CommandError> {
    if !entries.iter().any(|entry| {
        entry
            .result
            .as_ref()
            .is_ok_and(|report| report.scope == StackStatusScope::Mine)
    }) {
        return Ok(Cow::Borrowed(entries));
    }
    let dismissals = load(environment)?;
    if dismissals.is_empty() {
        return Ok(Cow::Borrowed(entries));
    }
    let mut visible = entries.to_vec();
    for entry in &mut visible {
        let Ok(report) = &mut entry.result else {
            continue;
        };
        if report.scope != StackStatusScope::Mine {
            continue;
        }
        let host = &report.repository.host;
        let slug = slug(&report.repository);
        let hidden = |row: &StackStatusRow| {
            matches!(
                row.lifecycle,
                RequestLifecycle::Closed | RequestLifecycle::Merged
            ) && row.request.as_ref().is_some_and(|request| {
                dismissals.contains(&(host.clone(), slug.clone(), request.number))
            })
        };
        let retained_branches = report
            .rows
            .iter()
            .filter(|row| !hidden(&row.value))
            .map(|row| row.value.branch.as_str())
            .collect::<BTreeSet<_>>();
        let bypassed = report
            .rows
            .iter()
            .filter(|row| {
                hidden(&row.value) && !retained_branches.contains(row.value.branch.as_str())
            })
            .map(|row| (row.value.branch.clone(), row.value.parent_branch.clone()))
            .collect::<BTreeMap<_, _>>();
        if !report.rows.iter().any(|row| hidden(&row.value)) {
            continue;
        }

        report.rows = order_rows(
            std::mem::take(&mut report.rows)
                .into_iter()
                .filter_map(|row| {
                    let mut row = row.value;
                    if hidden(&row) {
                        return None;
                    }
                    let mut visited = BTreeSet::new();
                    while let Some(parent) = row
                        .parent_branch
                        .as_ref()
                        .filter(|parent| bypassed.contains_key(*parent))
                    {
                        if !visited.insert(parent.clone()) {
                            row.parent_branch = None;
                            break;
                        }
                        row.parent_branch.clone_from(&bypassed[parent]);
                    }
                    Some(row)
                })
                .collect(),
        );
    }
    Ok(Cow::Owned(visible))
}

fn load(environment: &RuntimeEnvironment) -> Result<BTreeSet<(String, String, u64)>, CommandError> {
    if environment.home_dir().is_none()
        && environment
            .variable("XDG_STATE_HOME")
            .is_none_or(|value| value.is_empty())
    {
        return Ok(BTreeSet::new());
    }
    let path = path(environment)?;
    if !path.try_exists()? {
        return Ok(BTreeSet::new());
    }
    let connection =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(store_error)?;
    let mut query = connection
        .prepare("SELECT host, slug, number FROM dismissed_stack_requests")
        .map_err(store_error)?;
    let rows = query
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
        })
        .map_err(store_error)?;
    rows.map(|row| {
        let (host, slug, number) = row.map_err(store_error)?;
        Ok((host, slug, number.parse().map_err(store_error)?))
    })
    .collect()
}

fn path(environment: &RuntimeEnvironment) -> Result<PathBuf, CommandError> {
    Ok(pull_request_store_file(environment)?.with_file_name("stack-dismissals.sqlite"))
}

fn slug(repository: &RequestRepository) -> String {
    if repository.host == "github.com" {
        repository.slug.to_ascii_lowercase()
    } else {
        repository.slug.clone()
    }
}

fn store_error(error: impl fmt::Display) -> CommandError {
    CommandError::Check {
        message: format!("Stack dismissals: {error}"),
    }
}
