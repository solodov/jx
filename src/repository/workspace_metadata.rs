use std::collections::BTreeSet;

use super::*;

const WORKSPACE_METADATA_DIR: &str = ".jx";
const WORKSPACE_METADATA_FILE: &str = "workspace.toml";
const STACK_METADATA_FILE: &str = "stack.toml";
const WORKSPACE_METADATA_GITIGNORE: &str = ".gitignore";
const WORKSPACE_METADATA_GITIGNORE_CONTENT: &str = "/.gitignore\n/workspace.toml\n/stack.toml\n";

/// Local metadata stored inside one workspace checkout.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct WorkspaceMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<WorkspaceParentMetadata>,
}

/// Snapshot of the workspace that a child workspace was created from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct WorkspaceParentMetadata {
    pub workspace_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// Durable local PR stack state used to render and synchronize stack context.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct StackMetadata {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_item_handler_runs: Vec<StackMetadataWorkItemHandlerRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<StackMetadataNode>,
}

/// Successful work-item handler application recorded to avoid duplicate external side effects.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize)]
pub struct StackMetadataWorkItemHandlerRun {
    pub handler: String,
    pub work_id: String,
    pub pull_request: u64,
}

/// One pull-request node in a locally managed stack.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct StackMetadataNode {
    pub branch: String,
    pub base_branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_pull_request: Option<u64>,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub draft: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub merged: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub work_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixes_work_ids: Vec<String>,
}

impl WorkspaceMetadata {
    fn is_empty(&self) -> bool {
        self.task_id.is_none() && self.project.is_none() && self.parent.is_none()
    }
}

/// Reads workspace-local metadata, treating a missing metadata file as empty metadata.
pub fn read_workspace_metadata(root: &Path) -> Result<WorkspaceMetadata, RepositoryError> {
    read_metadata_file(&workspace_metadata_file(root))
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
struct StackMetadataFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repository: Option<RequestRepository>,
    #[serde(flatten)]
    stack: StackMetadata,
}

/// Chooses how to handle old stack files without an explicit repository binding.
#[derive(Clone, Copy)]
pub(crate) enum StackMetadataTrust {
    /// Preserve GitHub's existing local-cache behavior for unidentified legacy records.
    Legacy,
    /// Use only numbers that are bound or have a canonical URL for the current origin.
    Verified,
    /// Refuse to modify legacy state that could not safely be bound to the current origin.
    ExtendVerified,
}

/// Reads repo-local stack metadata, treating a missing stack file as empty state.
pub fn read_stack_metadata(root: &Path) -> Result<StackMetadata, RepositoryError> {
    read_metadata_file(&stack_metadata_file(root))
}

/// Checks the saved repository and handles legacy numbers without guessing their identity.
pub(crate) fn read_origin_stack_metadata(
    root: &Path,
    repository: &RequestRepository,
    trust: StackMetadataTrust,
) -> Result<StackMetadata, RepositoryError> {
    let mut file = scoped_stack_file(root, repository)?;
    if file.repository.is_none() {
        match trust {
            StackMetadataTrust::Legacy => {
                file.stack
                    .nodes
                    .retain(|node| node.url.is_none() || has_verified_request(node, repository));
            }
            StackMetadataTrust::Verified => {
                file.stack
                    .nodes
                    .retain(|node| has_verified_request(node, repository));
            }
            StackMetadataTrust::ExtendVerified => {
                if !file
                    .stack
                    .nodes
                    .iter()
                    .all(|node| has_verified_request(node, repository))
                {
                    return Err(RepositoryError::UnverifiedStackMetadata {
                        file: stack_metadata_file(root),
                        repository: repository.https_url(),
                    });
                }
            }
        }
    }
    Ok(file.stack)
}

fn scoped_stack_file(
    root: &Path,
    repository: &RequestRepository,
) -> Result<StackMetadataFile, RepositoryError> {
    let path = stack_metadata_file(root);
    let file: StackMetadataFile = read_metadata_file(&path)?;
    if let Some(saved) = &file.repository {
        if !saved.matches_repository(repository) {
            return Err(RepositoryError::StackMetadataOriginChanged {
                file: path,
                saved: saved.https_url(),
                current: repository.https_url(),
            });
        }
    }
    Ok(file)
}

fn has_verified_request(node: &StackMetadataNode, repository: &RequestRepository) -> bool {
    node.pull_request.is_none_or(|number| {
        node.url
            .as_deref()
            .is_some_and(|url| repository.matches_request_url(number, url))
    })
}

fn read_metadata_file<T>(file: &Path) -> Result<T, RepositoryError>
where
    T: Default + serde::de::DeserializeOwned,
{
    let contents = match fs::read_to_string(file) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(T::default());
        }
        Err(source) => {
            return Err(RepositoryError::WorkspaceMetadataRead {
                file: file.to_path_buf(),
                source,
            });
        }
    };

    toml::from_str(&contents).map_err(|source| RepositoryError::WorkspaceMetadataParse {
        file: file.to_path_buf(),
        source,
    })
}

/// Writes workspace-local metadata and keeps generated local metadata ignored by Git.
pub fn write_workspace_metadata(
    root: &Path,
    metadata: &WorkspaceMetadata,
) -> Result<(), RepositoryError> {
    let file = workspace_metadata_file(root);
    if metadata.is_empty() {
        ensure_metadata_directory_ignored(root)?;
        remove_metadata_file(file)?;
    } else {
        write_metadata_file(root, file, metadata)?;
    }
    Ok(())
}

/// Writes repo-local stack metadata and keeps generated local metadata ignored by Git.
pub fn write_stack_metadata(root: &Path, metadata: &StackMetadata) -> Result<(), RepositoryError> {
    let file = stack_metadata_file(root);
    if metadata.nodes.is_empty() && metadata.work_item_handler_runs.is_empty() {
        ensure_metadata_directory_ignored(root)?;
        remove_metadata_file(file)?;
    } else {
        write_metadata_file(root, file, metadata)?;
    }
    Ok(())
}

/// Binds state when all numbered entries have evidence for this repository.
pub(crate) fn write_origin_stack_metadata(
    root: &Path,
    repository: &RequestRepository,
    metadata: &StackMetadata,
) -> Result<(), RepositoryError> {
    let existing = scoped_stack_file(root, repository)?;
    if metadata.nodes.is_empty() && metadata.work_item_handler_runs.is_empty() {
        return write_stack_metadata(root, metadata);
    }
    let original = &existing.stack;
    let mut metadata = metadata.clone();
    if existing.repository.is_none() {
        // Refreshes by bare number can return a URL without proving the original association.
        let ambiguous = original
            .nodes
            .iter()
            .filter(|node| node.url.is_none())
            .filter_map(|node| node.pull_request)
            .collect::<BTreeSet<_>>();
        for node in &mut metadata.nodes {
            if node
                .pull_request
                .is_some_and(|number| ambiguous.contains(&number))
            {
                node.url = None;
            }
        }
    }
    let can_bind = metadata
        .nodes
        .iter()
        .any(|node| node.pull_request.is_some())
        && metadata
            .nodes
            .iter()
            .all(|node| has_verified_request(node, repository))
        && metadata.work_item_handler_runs.iter().all(|run| {
            let source = if original.work_item_handler_runs.contains(run) {
                original
            } else {
                &metadata
            };
            source.nodes.iter().any(|node| {
                node.pull_request == Some(run.pull_request)
                    && has_verified_request(node, repository)
            })
        });
    let file = StackMetadataFile {
        repository: existing
            .repository
            .or_else(|| can_bind.then(|| repository.clone())),
        stack: metadata,
    };
    write_metadata_file(root, stack_metadata_file(root), &file)
}

fn write_metadata_file<T>(root: &Path, file: PathBuf, metadata: &T) -> Result<(), RepositoryError>
where
    T: serde::Serialize,
{
    ensure_metadata_directory_ignored(root)?;
    let contents = toml::to_string(metadata).expect("workspace metadata serializes");
    fs::write(&file, contents)
        .map_err(|source| RepositoryError::WorkspaceMetadataWrite { file, source })
}

fn remove_metadata_file(file: PathBuf) -> Result<(), RepositoryError> {
    match fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(RepositoryError::WorkspaceMetadataWrite { file, source }),
    }
}

fn ensure_metadata_directory_ignored(root: &Path) -> Result<(), RepositoryError> {
    let directory = root.join(WORKSPACE_METADATA_DIR);
    fs::create_dir_all(&directory).map_err(|source| RepositoryError::WorkspaceMetadataWrite {
        file: directory.clone(),
        source,
    })?;

    let gitignore = directory.join(WORKSPACE_METADATA_GITIGNORE);
    fs::write(&gitignore, WORKSPACE_METADATA_GITIGNORE_CONTENT).map_err(|source| {
        RepositoryError::WorkspaceMetadataWrite {
            file: gitignore,
            source,
        }
    })
}

fn workspace_metadata_file(root: &Path) -> PathBuf {
    root.join(WORKSPACE_METADATA_DIR)
        .join(WORKSPACE_METADATA_FILE)
}

fn stack_metadata_file(root: &Path) -> PathBuf {
    root.join(WORKSPACE_METADATA_DIR).join(STACK_METADATA_FILE)
}

fn is_false(value: &bool) -> bool {
    !*value
}
