use super::*;
use jj_lib::{merged_tree::MergedTree, rewrite::merge_commit_trees};

/// Initializes the current directory as a Git-backed jj repository.
pub fn run_jj_git_init(current_dir: &Path) -> Result<(), JjError> {
    let status = Command::new("jj")
        .arg("--no-pager")
        .arg("--quiet")
        .arg("git")
        .arg("init")
        .current_dir(current_dir)
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|source| JjError::InitStart { source })?;

    if status.success() {
        Ok(())
    } else {
        Err(JjError::InitFailed {
            status: exit_status_summary(status),
        })
    }
}

/// Adds a jj workspace, recovering a stale Git registration at its destination if needed.
pub fn run_jj_workspace_add(
    current_dir: &Path,
    options: &WorkspaceAddOptions,
) -> Result<(), JjError> {
    let _guard = RepositoryLock::acquire(current_dir)?;
    preflight_workspace_add(current_dir, options)?;

    if let Some(parent) = options.destination.parent() {
        fs::create_dir_all(parent).map_err(|source| JjError::WorkspaceIo {
            action: "create workspace parent",
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let mut command = Command::new("jj");
    command
        .arg("--no-pager")
        .arg("--quiet")
        .arg("workspace")
        .arg("add")
        .arg("--name")
        .arg(&options.name);
    if let Some(revision) = &options.revision {
        command.arg("-r").arg(revision);
    }
    command.arg(&options.destination);

    let output = command
        .current_dir(current_dir)
        .stdin(Stdio::inherit())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|child| child.wait_with_output())
        .map_err(|source| JjError::WorkspaceAddStart { source })?;

    if output.status.success() {
        Ok(())
    } else {
        // jj creates the destination before invoking Git. Don't leave an empty
        // directory blocking retries, but preserve any partially created state.
        let _ = fs::remove_dir(&options.destination);
        Err(JjError::WorkspaceAddFailed {
            status: process_failure_summary(output.status, &output.stderr),
        })
    }
}

fn preflight_workspace_add(
    current_dir: &Path,
    options: &WorkspaceAddOptions,
) -> Result<(), JjError> {
    let destination_exists = match fs::symlink_metadata(&options.destination) {
        Ok(metadata) if metadata.is_dir() && directory_is_empty(&options.destination)? => true,
        Ok(_) => {
            return Err(JjError::WorkspacePathExists {
                path: options.destination.clone(),
            });
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(source) => {
            return Err(JjError::WorkspaceIo {
                action: "inspect workspace path",
                path: options.destination.clone(),
                source,
            });
        }
    };

    validate_workspace_shared_paths_untracked(
        current_dir,
        options.revision.as_deref(),
        &options.shared_paths,
    )?;
    let recovered = recover_stale_git_worktree(current_dir, options)?;
    if destination_exists && !recovered {
        return Err(JjError::WorkspacePathExists {
            path: options.destination.clone(),
        });
    }
    Ok(())
}

/// Clears only the destination's stale Git registration, never forcing locks or deleting contents.
fn recover_stale_git_worktree(
    current_dir: &Path,
    options: &WorkspaceAddOptions,
) -> Result<bool, JjError> {
    let workspace = JjWorkspace::load(find_jj_workspace_root(current_dir)?)?;
    // A workspace still tracked by jj needs an explicit forget, not Git-only recovery.
    if workspace
        .repo
        .view()
        .get_wc_commit_id(WorkspaceName::new(&options.name))
        .is_some()
    {
        return Ok(false);
    }
    let Ok(git_repo) = git::get_git_repo(workspace.repo.store()) else {
        return Ok(false);
    };
    let recovery_error = |message| JjError::WorkspaceGitRecovery {
        path: options.destination.clone(),
        message,
    };
    let destination = gix::path::realpath(current_dir.join(&options.destination))
        .map_err(|error| recovery_error(error.to_string()))?;
    let worktrees = git_repo
        .worktrees()
        .map_err(|error| recovery_error(error.to_string()))?;
    for worktree in worktrees {
        let Ok(base) = worktree.base() else {
            continue;
        };
        let Ok(base) = gix::path::realpath(base) else {
            continue;
        };
        if base != destination {
            continue;
        }
        if worktree.is_locked() {
            return Err(recovery_error(
                "worktree is locked; unlock it explicitly before reusing this path".to_owned(),
            ));
        }
        let subprocess_options =
            git::GitSubprocessOptions::from_settings(workspace.workspace.settings())
                .map_err(settings_error)?;
        // A failed jj add may have left an empty directory. remove_dir refuses
        // nonempty directories and symlinks, including ones created since preflight.
        match fs::remove_dir(&destination) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(recovery_error(error.to_string())),
        }
        // Unlike prune, this leaves every unrelated stale registration intact.
        // No --force: Git must also enforce its lock and worktree safety checks.
        let output = Command::new(&subprocess_options.executable_path)
            .arg("--git-dir")
            .arg(git_repo.common_dir())
            .args(["worktree", "remove", "--"])
            .arg(&destination)
            .envs(&subprocess_options.environment)
            .current_dir(current_dir)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| recovery_error(error.to_string()))?;
        if !output.status.success() {
            return Err(recovery_error(process_failure_summary(
                output.status,
                &output.stderr,
            )));
        }
        return Ok(true);
    }
    Ok(false)
}

/// Rejects tracked shared paths before creating or recovering the destination.
pub(super) fn validate_workspace_shared_paths_untracked(
    current_dir: &Path,
    revision: Option<&str>,
    shared_paths: &[String],
) -> Result<(), JjError> {
    if shared_paths.is_empty() {
        return Ok(());
    }

    let workspace_root = find_jj_workspace_root(current_dir)?;
    let workspace = JjWorkspace::load(workspace_root)?;
    let target_tree = if let Some(revision) = revision {
        workspace
            .resolve_single_revision(revision, "jx work add")?
            .tree()
    } else {
        // Keep the current-checkout guard and check what jj will actually check out.
        match workspace.current_commit() {
            Ok(current) => ensure_workspace_shared_paths_untracked(&current.tree(), shared_paths)?,
            Err(JjError::MissingWorkingCopy { .. }) => {}
            Err(error) => return Err(error),
        }
        default_workspace_add_tree(&workspace)?
    };
    ensure_workspace_shared_paths_untracked(&target_tree, shared_paths)
}

/// Resolves the parent revset used by `jj workspace add` when `-r` is omitted.
fn default_workspace_add_tree(workspace: &JjWorkspace) -> Result<MergedTree, JjError> {
    let revision = workspace
        .workspace
        .settings()
        .get_string("revsets.workspace-add")
        .map_err(settings_error)?;
    let parents = workspace.resolve_revisions(&revision, "revsets.workspace-add")?;
    if parents.is_empty() {
        return Err(JjError::RevisionNotFound { revision });
    }
    pollster::block_on(merge_commit_trees(workspace.repo.as_ref(), &parents))
        .map_err(|error| revision_error(&revision, error))
}

fn ensure_workspace_shared_paths_untracked(
    target_tree: &MergedTree,
    shared_paths: &[String],
) -> Result<(), JjError> {
    pollster::block_on(async {
        let mut tracked_paths = Vec::new();

        for path in shared_paths {
            let repo_path = RepoPath::from_internal_string(path).map_err(|source| {
                JjError::WorkspaceSharedPathInvalid {
                    path: path.clone(),
                    message: source.to_string(),
                }
            })?;
            let value =
                target_tree
                    .path_value(repo_path)
                    .await
                    .map_err(|source| JjError::Backend {
                        message: source.to_string(),
                    })?;
            if value.is_present() {
                tracked_paths.push(path.clone());
            }
        }

        if tracked_paths.is_empty() {
            Ok(())
        } else {
            Err(JjError::WorkspaceSharedPathsTracked {
                paths: tracked_paths,
            })
        }
    })
}

/// Returns the active jj workspace without resolving any other workspace paths.
pub fn current_workspace_entry(current_dir: &Path) -> Result<WorkspaceEntry, JjError> {
    let workspace_root = find_jj_workspace_root(current_dir)?;
    let name = JjWorkspace::load(&workspace_root)?.workspace_name();
    Ok(WorkspaceEntry {
        name,
        root: workspace_root,
        is_current: true,
    })
}

/// Lists jj workspaces with their root paths and current-workspace marker.
pub fn jj_workspace_entries(current_dir: &Path) -> Result<Vec<WorkspaceEntry>, JjError> {
    let _guard = RepositoryLock::acquire(current_dir)?;
    let current_entry = current_workspace_entry(current_dir)?;
    let workspace_root = current_entry.root.clone();
    let current_workspace = current_entry.name.clone();
    let output = Command::new("jj")
        .arg("--no-pager")
        .arg("--color=never")
        .arg("workspace")
        .arg("list")
        .args(["-T", "name ++ \":\\n\""])
        .current_dir(current_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .and_then(|child| child.wait_with_output())
        .map_err(|source| JjError::WorkspaceListStart { source })?;

    if !output.status.success() {
        return Err(JjError::WorkspaceListFailed {
            status: exit_status_summary(output.status),
        });
    }

    let stdout = String::from_utf8(output.stdout)
        .map_err(|source| JjError::WorkspaceListDecode { source })?;
    workspace_names_from_jj_list(&stdout)
        .into_iter()
        .filter_map(|name| {
            let is_current = name == current_workspace;
            let root = if is_current {
                Ok(workspace_root.clone())
            } else {
                jj_workspace_root(current_dir, &name)
            };
            match root {
                Ok(root) => Some(Ok(WorkspaceEntry {
                    root,
                    is_current,
                    name,
                })),
                Err(error) if workspace_root_is_missing_recorded_path(&error) => None,
                Err(error) => Some(Err(error)),
            }
        })
        .collect()
}

/// Forgets and unlinks a jj workspace after moving its directory aside, then deletes it.
pub fn remove_jj_workspace(
    current_dir: &Path,
    options: &WorkspaceRemoveOptions,
) -> Result<(), JjError> {
    let _guard = RepositoryLock::acquire(current_dir)?;
    // Move the process itself to the safe operation directory before deleting so
    // removing the current workspace cannot leave the `jx` process inside it.
    std::env::set_current_dir(current_dir).map_err(|source| JjError::WorkspaceIo {
        action: "enter workspace deletion directory",
        path: current_dir.to_path_buf(),
        source,
    })?;
    let tombstone = unique_tombstone_path(&options.root)?;
    fs::rename(&options.root, &tombstone).map_err(|source| JjError::WorkspaceIo {
        action: "move workspace aside",
        path: options.root.clone(),
        source,
    })?;

    if let Err(error) = run_jj_workspace_forget(current_dir, &options.name) {
        if let Err(rollback) = fs::rename(&tombstone, &options.root) {
            return Err(JjError::WorkspaceRemove {
                name: options.name.clone(),
                message: format!(
                    "forget failed ({error}); rollback from `{}` failed: {rollback}",
                    tombstone.display()
                ),
            });
        }
        return Err(error);
    }

    // The recorded path no longer exists, so `jj workspace forget` cannot
    // unlink its Git worktree. Use the moved gitlink before deleting it.
    if tombstone.join(".git").is_file() {
        let workspace = JjWorkspace::load(current_dir)?;
        let subprocess_options =
            git::GitSubprocessOptions::from_settings(workspace.workspace.settings())
                .map_err(settings_error)?;
        git::unlink_worktree(workspace.repo.store(), subprocess_options, &tombstone).map_err(
            |error| JjError::WorkspaceRemove {
                name: options.name.clone(),
                message: format!(
                    "could not unlink Git worktree at `{}`: {error}",
                    tombstone.display()
                ),
            },
        )?;
    }

    fs::remove_dir_all(&tombstone).map_err(|source| JjError::WorkspaceIo {
        action: "delete moved workspace",
        path: tombstone,
        source,
    })?;
    remove_empty_workspace_dirs(&options.root, &options.cleanup_root)
}

pub(super) fn remove_empty_workspace_dirs(
    workspace_root: &Path,
    cleanup_root: &Path,
) -> Result<(), JjError> {
    if !workspace_root.starts_with(cleanup_root) {
        return Err(JjError::WorkspaceRemove {
            name: workspace_root.display().to_string(),
            message: format!(
                "workspace root is outside cleanup root `{}`",
                cleanup_root.display()
            ),
        });
    }

    let mut cursor = workspace_root.parent();
    while let Some(path) = cursor {
        if !path.starts_with(cleanup_root) {
            break;
        }
        if !directory_is_empty(path)? {
            break;
        }
        match fs::remove_dir(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => break,
            Err(source) => {
                return Err(JjError::WorkspaceIo {
                    action: "delete empty workspace directory",
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
        if path == cleanup_root {
            break;
        }
        cursor = path.parent();
    }

    Ok(())
}

fn directory_is_empty(path: &Path) -> Result<bool, JjError> {
    let mut entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(source) => {
            return Err(JjError::WorkspaceIo {
                action: "read workspace directory",
                path: path.to_path_buf(),
                source,
            });
        }
    };

    match entries.next() {
        Some(Ok(_)) => Ok(false),
        Some(Err(source)) => Err(JjError::WorkspaceIo {
            action: "read workspace directory",
            path: path.to_path_buf(),
            source,
        }),
        None => Ok(true),
    }
}

fn process_failure_summary(status: std::process::ExitStatus, stderr: &[u8]) -> String {
    let status = exit_status_summary(status);
    let stderr = String::from_utf8_lossy(stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        status
    } else {
        format!("{status}: {stderr}")
    }
}

pub(super) fn workspace_names_from_jj_list(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| line.split_once(':').map(|(name, _)| name.trim()))
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn jj_workspace_root(current_dir: &Path, name: &str) -> Result<PathBuf, JjError> {
    let output = Command::new("jj")
        .arg("--no-pager")
        .arg("--color=never")
        .arg("workspace")
        .arg("root")
        .arg("--name")
        .arg(name)
        .current_dir(current_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|child| child.wait_with_output())
        .map_err(|source| JjError::WorkspaceRootStart { source })?;

    if !output.status.success() {
        return Err(JjError::WorkspaceRootFailed {
            name: name.to_owned(),
            status: process_failure_summary(output.status, &output.stderr),
        });
    }

    let stdout =
        String::from_utf8(output.stdout).map_err(|source| JjError::WorkspaceRootDecode {
            name: name.to_owned(),
            source,
        })?;
    Ok(PathBuf::from(stdout.trim_end_matches(['\r', '\n'])))
}

pub(super) fn workspace_root_is_missing_recorded_path(error: &JjError) -> bool {
    matches!(
        error,
        JjError::WorkspaceRootFailed { status, .. }
            if status.contains("has no recorded path")
    )
}

fn run_jj_workspace_forget(current_dir: &Path, name: &str) -> Result<(), JjError> {
    let status = Command::new("jj")
        .arg("--no-pager")
        .arg("--quiet")
        .arg("workspace")
        .arg("forget")
        .arg(name)
        .current_dir(current_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|source| JjError::WorkspaceForgetStart {
            name: name.to_owned(),
            source,
        })?;

    if status.success() {
        Ok(())
    } else {
        Err(JjError::WorkspaceForgetFailed {
            name: name.to_owned(),
            status: exit_status_summary(status),
        })
    }
}

fn unique_tombstone_path(root: &Path) -> Result<PathBuf, JjError> {
    let parent = root.parent().ok_or_else(|| JjError::WorkspaceRemove {
        name: root.display().to_string(),
        message: "workspace root has no parent directory".to_owned(),
    })?;
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| JjError::WorkspaceRemove {
            name: root.display().to_string(),
            message: "workspace root name is not valid UTF-8".to_owned(),
        })?;

    for attempt in 0..100 {
        let candidate = parent.join(format!(
            ".jx-deleting-{name}-{}-{attempt}",
            std::process::id()
        ));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }

    Err(JjError::WorkspaceRemove {
        name: name.to_owned(),
        message: "could not allocate a temporary deletion path".to_owned(),
    })
}
