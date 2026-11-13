//! Exact file batches for ignored workspace state, without rewriting a JJ commit.

use super::*;
use std::io::Write as _;

#[derive(Clone)]
struct LocalFile {
    content: Vec<u8>,
    permissions: Option<fs::Permissions>,
}

/// Validates the complete batch in memory before writing any working files.
pub(super) fn apply_local_batch(
    root: &Path,
    batch: &ChangeBatch,
) -> Result<ChangeApplyResult, JjError> {
    let mut files = BTreeMap::new();
    for operation in &batch.operations {
        match operation {
            FileOperation::Edit { path, edits } => {
                load_file(root, &mut files, path)?;
                let mut file = require_file(&files, path)?.clone();
                let original = std::str::from_utf8(&file.content).map_err(change_request_error)?;
                file.content = batch::replace_exact(original, edits)?.into_bytes();
                files.insert(path.clone(), Some(file));
            }
            FileOperation::Write { path, content } => {
                load_file(root, &mut files, path)?;
                let permissions = files[path]
                    .as_ref()
                    .and_then(|file| file.permissions.clone());
                files.insert(
                    path.clone(),
                    Some(LocalFile {
                        content: content.as_bytes().to_vec(),
                        permissions,
                    }),
                );
            }
            FileOperation::Delete { path } => {
                load_file(root, &mut files, path)?;
                require_file(&files, path)?;
                files.insert(path.clone(), None);
            }
            FileOperation::Move { from, to } => {
                load_file(root, &mut files, from)?;
                load_file(root, &mut files, to)?;
                let file = require_file(&files, from)?.clone();
                if files[to].is_some() {
                    return Err(change_request_error("move destination already exists"));
                }
                files.insert(from.clone(), None);
                files.insert(to.clone(), Some(file));
            }
        }
    }
    validate_parent_paths(&files)?;
    let working_files = files.keys().cloned().collect();
    let mut updates = Vec::new();
    for (path, file) in files {
        let destination = checked_local_path(root, &path)?;
        let original = read_local_file(&destination)?;
        match file {
            Some(file) => {
                if original.as_ref().is_some_and(|original| {
                    original.content == file.content
                        && file.permissions.as_ref().is_none_or(|permissions| {
                            original.permissions.as_ref() == Some(permissions)
                        })
                }) {
                    continue;
                }
                let parent = destination.parent().unwrap();
                fs::create_dir_all(parent).map_err(change_request_error)?;
                let mut temporary = tempfile::Builder::new()
                    .prefix(".jx-edit-")
                    .make_in(parent, |path| {
                        fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(path)
                    })
                    .map_err(change_request_error)?;
                temporary
                    .write_all(&file.content)
                    .map_err(change_request_error)?;
                if let Some(permissions) = file.permissions {
                    temporary
                        .as_file()
                        .set_permissions(permissions)
                        .map_err(change_request_error)?;
                }
                updates.push((destination, Some(temporary)));
            }
            None if original.is_some() => updates.push((destination, None)),
            None => {}
        }
    }
    let changed = !updates.is_empty();
    for (destination, temporary) in updates {
        match temporary {
            Some(temporary) => {
                temporary
                    .persist(&destination)
                    .map_err(change_request_error)?;
            }
            None => fs::remove_file(&destination).map_err(change_request_error)?,
        }
    }
    Ok(ChangeApplyResult::WorkingFiles {
        changed,
        working_files,
    })
}

/// Refuses symlinks and non-directory parents before accessing a workspace path.
pub(super) fn checked_local_path(root: &Path, path: &str) -> Result<PathBuf, JjError> {
    batch::validate_path(path)?;
    let mut current = root.to_path_buf();
    let mut components = path.split('/').peekable();
    while let Some(component) = components.next() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                let valid = if components.peek().is_some() {
                    metadata.is_dir()
                } else {
                    metadata.is_file()
                };
                if !valid {
                    return Err(change_request_error(
                        "working paths must be regular files with ordinary directory parents, not symlinks",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(change_request_error(error)),
        }
    }
    Ok(current)
}

fn validate_parent_paths(files: &BTreeMap<String, Option<LocalFile>>) -> Result<(), JjError> {
    for path in files.keys() {
        let mut parent = Path::new(path).parent();
        while let Some(directory) = parent {
            if files
                .get(directory.to_str().unwrap())
                .is_some_and(Option::is_some)
            {
                return Err(change_request_error(
                    "path parents must be directories, not batch file destinations",
                ));
            }
            parent = directory.parent();
        }
    }
    Ok(())
}

fn load_file(
    root: &Path,
    files: &mut BTreeMap<String, Option<LocalFile>>,
    path: &str,
) -> Result<(), JjError> {
    if !files.contains_key(path) {
        let destination = checked_local_path(root, path)?;
        files.insert(path.to_owned(), read_local_file(&destination)?);
    }
    Ok(())
}

fn read_local_file(path: &Path) -> Result<Option<LocalFile>, JjError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(Some(LocalFile {
            content: fs::read(path).map_err(change_request_error)?,
            permissions: Some(metadata.permissions()),
        })),
        Ok(_) => Err(change_request_error(
            "the path must name a regular file, not a directory or symlink",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(change_request_error(error)),
    }
}

fn require_file<'a>(
    files: &'a BTreeMap<String, Option<LocalFile>>,
    path: &str,
) -> Result<&'a LocalFile, JjError> {
    files[path]
        .as_ref()
        .ok_or_else(|| change_request_error(format!("file does not exist: {path}")))
}
