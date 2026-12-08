use super::*;
use serde::{Deserialize, Serialize};
use std::io::Write as _;

/// Project-scoped GitLab publishing state. GitHub's stack file is not used here.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct GitLabStackState {
    pub host: String,
    pub project: String,
    pub project_id: u64,
    pub branches: BTreeMap<String, PublishedGitLabBranch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct PublishedGitLabBranch {
    pub change_id: String,
    pub target_branch: String,
    pub pushed_commit: String,
    pub iid: u64,
}

/// Serializes stack mutations across all checkouts of this project layout.
pub(crate) struct GitLabStackFile {
    path: PathBuf,
    _lock: fs::File,
}

impl GitLabStackFile {
    /// Does not create metadata during local-only sync when nothing has been published.
    pub(crate) fn open(root: &Path, create: bool) -> Result<Option<Self>, RepositoryError> {
        let directory = root.join(WORKSPACE_METADATA_DIR).join("gitlab");
        let path = directory.join("stack.toml");
        if !create
            && !path
                .try_exists()
                .map_err(|source| RepositoryError::WorkspaceMetadataRead {
                    file: path.clone(),
                    source,
                })?
        {
            return Ok(None);
        }
        fs::create_dir_all(&directory).map_err(|source| write_error(&directory, source))?;
        let ignore = directory.join(".gitignore");
        fs::write(&ignore, "*\n").map_err(|source| write_error(&ignore, source))?;
        let lock_path = directory.join("stack.lock");
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|source| write_error(&lock_path, source))?;
        lock.try_lock()
            .map_err(|source| write_error(&lock_path, source.into()))?;
        Ok(Some(Self { path, _lock: lock }))
    }

    /// Reads and checks the request/branch identities that subsequent sync is allowed to push.
    pub(crate) fn read(&self) -> Result<Option<GitLabStackState>, RepositoryError> {
        let state: Option<GitLabStackState> = read_optional_metadata_file(&self.path)?;
        if let Some(state) = &state {
            let mut iids = BTreeSet::new();
            let mut changes = BTreeSet::new();
            if state.project_id == 0
                || state.branches.iter().any(|(branch, node)| {
                    branch.is_empty()
                        || node.change_id.is_empty()
                        || node.target_branch.is_empty()
                        || node.target_branch == *branch
                        || node.pushed_commit.is_empty()
                        || node.iid == 0
                        || !iids.insert(node.iid)
                        || !changes.insert(&node.change_id)
                })
            {
                return Err(RepositoryError::InvalidConfig {
                    file: self.path.display().to_string(),
                    message: "invalid or duplicate GitLab stack identity".to_owned(),
                });
            }
        }
        Ok(state)
    }

    /// Saves one successful MR at a time so a partial publish is safe to retry.
    pub(crate) fn write(&self, state: &GitLabStackState) -> Result<(), RepositoryError> {
        let contents = toml::to_string(state).expect("GitLab stack state serializes");
        let directory = self.path.parent().expect("GitLab stack state is in .jx");
        let mut file = tempfile::NamedTempFile::new_in(directory)
            .map_err(|source| write_error(&self.path, source))?;
        file.write_all(contents.as_bytes())
            .map_err(|source| write_error(&self.path, source))?;
        file.persist(&self.path)
            .map_err(|error| write_error(&self.path, error.error))?;
        Ok(())
    }
}

fn write_error(file: &Path, source: io::Error) -> RepositoryError {
    RepositoryError::WorkspaceMetadataWrite {
        file: file.to_path_buf(),
        source,
    }
}
