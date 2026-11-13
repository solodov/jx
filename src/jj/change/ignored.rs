//! Routes ignore-matching paths using the workspace's effective Git ignore rules.

use super::*;
use jj_lib::{gitignore::GitIgnoreFile, repo_path::RepoPathBuf};

impl JjWorkspace {
    /// Classifies a complete batch before either history or working files are changed.
    pub(super) fn batch_is_ignored(&self, batch: &ChangeBatch) -> Result<bool, JjError> {
        let base = self.change_base_ignores()?;
        let mut ignored = None;
        for operation in &batch.operations {
            let paths = match operation {
                FileOperation::Edit { path, .. }
                | FileOperation::Write { path, .. }
                | FileOperation::Delete { path } => vec![path.as_str()],
                FileOperation::Move { from, to } => vec![from.as_str(), to.as_str()],
            };
            for path in paths {
                let matches = self.change_path_is_ignored(&base, path)?;
                if ignored.is_some_and(|previous| previous != matches) {
                    return Err(change_request_error(
                        "ignored working files and revision files need separate batches; moves cannot cross that boundary",
                    ));
                }
                ignored = Some(matches);
            }
        }
        Ok(ignored.unwrap_or(false))
    }

    fn change_path_is_ignored(
        &self,
        base: &Arc<GitIgnoreFile>,
        path: &str,
    ) -> Result<bool, JjError> {
        let root = self.workspace.workspace_root();
        let mut ignores = base
            .chain_with_file(RepoPath::root(), root.join(".gitignore"))
            .map_err(change_request_error)?;
        let mut directory = RepoPathBuf::root();
        let path = RepoPath::from_internal_string(path).map_err(change_request_error)?;
        let mut components = path.components().peekable();
        while let Some(component) = components.next() {
            let child = directory.join(component);
            if components.peek().is_none() {
                return Ok(
                    if fs::symlink_metadata(root.join(child.as_internal_file_string()))
                        .is_ok_and(|metadata| metadata.is_dir())
                    {
                        ignores.matches_dir(&child)
                    } else {
                        ignores.matches_file(&child)
                    },
                );
            }
            // An excluded directory cannot be re-included by rules below it.
            if ignores.matches_dir(&child) {
                return Ok(true);
            }
            let directory_path = root.join(child.as_internal_file_string());
            if fs::symlink_metadata(&directory_path).is_ok_and(|metadata| !metadata.is_dir()) {
                return Ok(false);
            }
            ignores = ignores
                .chain_with_file(&child, directory_path.join(".gitignore"))
                .map_err(change_request_error)?;
            directory = child;
        }
        Ok(false)
    }

    /// Loads the same global and repository-local excludes used by JJ snapshotting.
    fn change_base_ignores(&self) -> Result<Arc<GitIgnoreFile>, JjError> {
        let mut ignores = GitIgnoreFile::empty();
        if let Ok(backend) = git::get_git_backend(self.repo.store()) {
            let git_repo = backend.git_repo();
            if let Some(path) =
                excludes_file(&git_repo.config_snapshot(), self.workspace.workspace_root())
            {
                ignores = ignores
                    .chain_with_file(RepoPath::root(), path)
                    .map_err(change_request_error)?;
            }
            ignores = ignores
                .chain_with_file(
                    RepoPath::root(),
                    backend.git_repo_path().join("info/exclude"),
                )
                .map_err(change_request_error)?;
        } else if let Ok(config) = gix::config::File::from_globals() {
            if let Some(path) = excludes_file(&config, self.workspace.workspace_root()) {
                ignores = ignores
                    .chain_with_file(RepoPath::root(), path)
                    .map_err(change_request_error)?;
            }
        }
        Ok(ignores)
    }
}

fn excludes_file(config: &gix::config::File, root: &Path) -> Option<PathBuf> {
    let environment = jj_cli::config::ConfigEnv::from_environment();
    if let Some(value) = config.string("core.excludesFile") {
        let value = std::str::from_utf8(&value).ok()?;
        Some(root.join(jj_lib::file_util::expand_home_path(
            value,
            environment.home_dir(),
        )))
    } else {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| environment.home_dir().map(|home| home.join(".config")))?;
        Some(config_home.join("git/ignore"))
    }
}
