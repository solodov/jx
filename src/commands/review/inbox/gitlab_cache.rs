use super::*;

const CACHE_VERSION: u8 = 1;

/// Keeps offline reads and stale fallback isolated to the credential that fetched the inbox.
pub(super) struct GitLabInboxCache {
    path: PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct GitLabInboxSnapshot {
    version: u8,
    #[serde(default)]
    pub(super) started_at_us: i64,
    pub(super) inbox: GitLabReviewInbox,
}

impl GitLabInboxSnapshot {
    /// Records when listing began so an older observation cannot clear a later dismissal.
    pub(super) fn new(started_at_us: i64, inbox: GitLabReviewInbox) -> Self {
        Self {
            version: CACHE_VERSION,
            started_at_us,
            inbox,
        }
    }
}

impl GitLabInboxCache {
    pub(super) fn for_token(
        environment: &RuntimeEnvironment,
        source: &TokenSource,
    ) -> Result<Self, CommandError> {
        let token = source
            .token(environment)
            .map_err(|error| CommandError::Check {
                message: error.to_string(),
            })?
            .ok_or_else(|| CommandError::Check {
                message: "GitLab review needs JX_GITLAB_TOKEN".to_owned(),
            })?;
        let fingerprint = Sha256::digest(token.trim())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let root = pull_request_store_file(environment)?.with_file_name("gitlab-review-inboxes");
        Ok(Self {
            path: root.join(format!("{fingerprint}.json")),
        })
    }

    pub(super) fn read(&self) -> Result<Option<GitLabInboxSnapshot>, CommandError> {
        let contents = match fs::read(&self.path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let cached: GitLabInboxSnapshot = serde_json::from_slice(&contents).map_err(cache_error)?;
        if cached.version != CACHE_VERSION {
            return Err(cache_error("unsupported version"));
        }
        Ok(Some(cached))
    }

    pub(super) fn write(&self, snapshot: &GitLabInboxSnapshot) -> Result<(), CommandError> {
        let directory = self
            .path
            .parent()
            .expect("GitLab inbox has a cache directory");
        fs::create_dir_all(directory)?;
        let mut tempfile = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(tempfile.as_file_mut(), snapshot).map_err(cache_error)?;
        tempfile.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }
}

fn cache_error(error: impl std::fmt::Display) -> CommandError {
    CommandError::Check {
        message: format!("could not read or write the GitLab review cache: {error}"),
    }
}
