use super::*;
use crate::gitlab::GitLabIncomingReview;
use rusqlite::{params, Connection};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS dismissals (
    viewer_id INTEGER NOT NULL,
    project TEXT NOT NULL,
    iid INTEGER NOT NULL,
    head_oid TEXT NOT NULL,
    requested_at TEXT,
    draft INTEGER NOT NULL,
    changed_at_us INTEGER NOT NULL,
    PRIMARY KEY (viewer_id, project, iid)
)";

/// Dismissals belong to a GitLab account and target project, not a checkout or token.
pub(super) struct GitLabDismissals {
    db: Connection,
    viewer: i64,
}

#[derive(Debug)]
pub(super) struct DismissedReview {
    pub(super) project: String,
    pub(super) iid: u64,
    head_oid: String,
    requested_at: Option<String>,
    draft: bool,
    pub(super) changed_at_us: i64,
}

impl GitLabDismissals {
    /// Opens existing state for display, creating storage only for a dismissal write.
    pub(super) fn open(
        environment: &RuntimeEnvironment,
        viewer: u64,
        create: bool,
    ) -> Result<Option<Self>, CommandError> {
        let path =
            pull_request_store_file(environment)?.with_file_name("gitlab-review-dismissals.sqlite");
        if !create && !path.try_exists()? {
            return Ok(None);
        }
        if create {
            fs::create_dir_all(path.parent().expect("dismissals have a state directory"))?;
        }
        let db = Connection::open(path).map_err(store_error)?;
        if create {
            db.execute(TABLE, []).map_err(store_error)?;
        }
        Ok(Some(Self {
            db,
            viewer: database_id(viewer)?,
        }))
    }

    pub(super) fn all(&self) -> Result<Vec<DismissedReview>, CommandError> {
        let mut query = self.db.prepare("SELECT project, iid, head_oid, requested_at, draft, changed_at_us FROM dismissals WHERE viewer_id = ?").map_err(store_error)?;
        let rows = query
            .query_map([self.viewer], |row| {
                let iid: i64 = row.get(1)?;
                Ok(DismissedReview {
                    project: row.get(0)?,
                    iid: iid
                        .try_into()
                        .map_err(|_| rusqlite::Error::IntegralValueOutOfRange(1, iid))?,
                    head_oid: row.get(2)?,
                    requested_at: row.get(3)?,
                    draft: row.get(4)?,
                    changed_at_us: row.get(5)?,
                })
            })
            .map_err(store_error)?;
        rows.collect::<rusqlite::Result<_>>().map_err(store_error)
    }

    /// Attaches a dismissal to the observed head and reviewer assignment.
    pub(super) fn dismiss(&self, request: &GitLabIncomingReview) -> Result<(), CommandError> {
        let head = request
            .status
            .latest_commit_oid
            .as_deref()
            .filter(|head| !head.is_empty())
            .ok_or_else(|| {
                review_dismiss_usage_error(
                    "cannot dismiss this merge request without a verified head from GitLab",
                )
            })?;
        self.db.execute(
            "INSERT INTO dismissals (viewer_id, project, iid, head_oid, requested_at, draft, changed_at_us)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(viewer_id, project, iid) DO UPDATE SET head_oid = ?4, requested_at = ?5, draft = ?6, changed_at_us = ?7",
            params![self.viewer, request.repository.slug, database_id(request.status.number)?, head, assignment_key(request), request.status.draft, chrono::Utc::now().timestamp_micros()],
        ).map_err(store_error)?;
        Ok(())
    }

    /// Removes only the version read by the caller, leaving a concurrent dismissal alone.
    pub(super) fn remove(&self, dismissal: &DismissedReview) -> Result<bool, CommandError> {
        self.db.execute(
            "DELETE FROM dismissals WHERE viewer_id = ? AND project = ? AND iid = ? AND changed_at_us = ?",
            params![self.viewer, dismissal.project, database_id(dismissal.iid)?, dismissal.changed_at_us],
        ).map(|count| count > 0).map_err(store_error)
    }
}

impl DismissedReview {
    /// Detects a new head, a changed assignment, or a draft that became ready.
    pub(super) fn matches(&self, request: &GitLabIncomingReview) -> bool {
        self.project == request.repository.slug
            && self.iid == request.status.number
            && request.status.latest_commit_oid.as_deref() == Some(self.head_oid.as_str())
            && self.requested_at.as_deref() == assignment_key(request)
            && !(self.draft && !request.status.draft)
    }
}

/// Uses the existing timestamp slot to distinguish unclaimed requests from assignments
/// whose timestamp is unavailable, without invalidating older dismissals.
fn assignment_key(request: &GitLabIncomingReview) -> Option<&str> {
    if request.unclaimed {
        Some("unclaimed")
    } else {
        request.requested_at.as_deref()
    }
}

fn database_id(id: u64) -> Result<i64, CommandError> {
    i64::try_from(id).map_err(|_| CommandError::Check {
        message: "GitLab review identifier exceeds the storage range".to_owned(),
    })
}

fn store_error(error: rusqlite::Error) -> CommandError {
    CommandError::Check {
        message: format!("GitLab review dismissals: {error}"),
    }
}
