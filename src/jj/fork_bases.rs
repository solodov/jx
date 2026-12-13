use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::io::Write as _;

pub(super) const UPSTREAM_REMOTE: &str = "upstream";
const ORIGIN_HEAD_CACHE: &str = "jx-origin-head.json";

/// Branch names for a fork whose default branch is separate from its upstream mirror.
pub(super) struct ForkBases {
    pub default: String,
    pub mirror: String,
}

impl ForkBases {
    /// Loads both published tips from origin, in default and mirror order.
    pub(super) fn origin_tips(&self, repo: &ReadonlyRepo) -> Result<(Commit, Commit), JjError> {
        Ok((
            load_origin_branch(repo, &self.default)?,
            load_origin_branch(repo, &self.mirror)?,
        ))
    }
}

impl JjWorkspace {
    /// Detects a split fork from cached upstream refs and the advertised origin default.
    pub(super) fn detect_fork_bases(&self) -> Result<Option<ForkBases>, JjError> {
        let Some(mirror) = mirror_candidate(&self.repo) else {
            return Ok(None);
        };
        let Some(origin_fingerprint) = origin_fingerprint(&self.repo) else {
            return Ok(None);
        };
        // Use the advertised default for mutations and their preflight checks.
        let default = live_remote_default_branch(&self.repo, ORIGIN_REMOTE_NAME)
            .ok_or(JjError::SyncOriginDefaultUnknown)?;
        cache_origin_default(&self.workspace, origin_fingerprint, &default);
        Ok((default != mirror).then_some(ForkBases { default, mirror }))
    }
}

/// Resolves the same fork roles for log rendering without contacting either remote.
pub(super) fn cached_fork_bases(workspace: &Workspace, repo: &ReadonlyRepo) -> Option<ForkBases> {
    let cache = read_origin_cache(workspace)?;
    if origin_fingerprint(repo)? != cache.origin_fingerprint {
        return None;
    }
    let default = cache.branch;
    let mirror = mirror_candidate(repo)?;
    (default != mirror).then_some(ForkBases { default, mirror })
}

fn mirror_candidate(repo: &ReadonlyRepo) -> Option<String> {
    let view = repo.view();
    let candidates = view
        .remote_bookmarks(RemoteName::new(UPSTREAM_REMOTE))
        .filter_map(|(name, remote_ref)| {
            remote_ref.target.as_normal().map(|id| TrunkCandidate {
                branch: name.as_str().to_owned(),
                commit_id: id.clone(),
            })
        })
        .collect();
    let mirror = select_trunk_candidate_with_hint(UPSTREAM_REMOTE, candidates, Vec::new(), None)
        .ok()?
        .branch;
    let bookmark = RefName::new(&mirror);
    let has_origin_counterpart = view
        .get_remote_bookmark(bookmark.to_remote_symbol(RemoteName::new(ORIGIN_REMOTE_NAME)))
        .target
        .is_present()
        || view.get_local_bookmark(bookmark).is_present();
    has_origin_counterpart.then_some(mirror)
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct CachedOriginHead {
    origin_fingerprint: [u8; 32],
    branch: String,
}

/// Saves verified branch discovery for log. Failure to cache must not block sync.
fn cache_origin_default(workspace: &Workspace, origin_fingerprint: [u8; 32], branch: &str) {
    let cache = CachedOriginHead {
        origin_fingerprint,
        branch: branch.to_owned(),
    };
    if read_origin_cache(workspace).as_ref() != Some(&cache) {
        let _ = write_origin_cache(workspace, &cache);
    }
}

fn read_origin_cache(workspace: &Workspace) -> Option<CachedOriginHead> {
    let bytes = fs::read(workspace.repo_path().join(ORIGIN_HEAD_CACHE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_origin_cache(workspace: &Workspace, cache: &CachedOriginHead) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(workspace.repo_path())?;
    serde_json::to_writer(&mut file, cache)?;
    file.flush()?;
    file.persist(workspace.repo_path().join(ORIGIN_HEAD_CACHE))?;
    Ok(())
}

fn origin_fingerprint(repo: &ReadonlyRepo) -> Option<[u8; 32]> {
    let git_repo = git::get_git_repo(repo.store()).ok()?;
    let remote = git_repo.try_find_remote(ORIGIN_REMOTE_NAME)?.ok()?;
    let url = remote.url(gix::remote::Direction::Fetch)?;
    // Scope the cache to this origin without storing a URL that may contain credentials.
    Some(Sha256::digest(url.to_string().as_bytes()).into())
}
