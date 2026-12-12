//! Domain services for workflow command behavior.
//!
//! Command handlers load repository context and integration boundaries, then
//! delegate to this module for deterministic readiness, per-remote freshness,
//! bookmark, push, sync, and pull-request decisions. `check`, `remote-status`,
//! `fetch`, push planning, sync guards, and stack PR planning are implemented
//! here so they can be tested with fake jj/GitHub boundaries.

use std::collections::{BTreeMap, BTreeSet};

use thiserror::Error;

use crate::{
    github::{
        CommitComparison, ComparisonStatus, GitHubClient, GitHubError, LabelApplyResult,
        PullRequestAutoMergeStatus, PullRequestCheck, PullRequestCheckStatus, PullRequestCreate,
        PullRequestHead, PullRequestMergeStatus, PullRequestReviewStatus, PullRequestStatusRecord,
        PullRequestUpdate, RepositoryAccess, ReviewerCandidate, ReviewerSelection,
        ReviewerSyncResult, ReviewerTarget,
    },
    jj::{
        BookmarkUpdate, FetchOutcome, ForkSyncBranchOutcome, ForkSyncBranchPlan, GitRemoteUpdate,
        LocalStackBranch, PushOutcome, SkippedPushBookmarkSummary, StatusRemoteFacts,
        StatusWorkspaceFacts, SyncPushOutcome, TrackedPushOutcome, TrunkStateSummary,
        WorkspaceFacts,
    },
    repository::{
        GitHubRepository, PullRequestEventPredicate, PullRequestEventQuery, RepoEvent,
        RepoEventHandler, RepoEventHandlerRun, RepoReviewConfig, RepoStackStatusConfig,
        RepositoryContext, RepositoryError, StackMetadata, StackMetadataNode,
    },
};

mod bookmark;
mod errors;
mod feedback;
mod fork;
mod gitlab_remote_status;
mod gitlab_stack_status;
mod gitlab_sync;
mod pr_actions;
mod pull_request;
mod pull_request_record;
mod pull_request_stack;
mod push;
mod readiness;
mod reports;
mod request_retirement;
mod review;
mod stack_requests;
mod status;
mod sync;

pub use bookmark::*;
pub use errors::*;
pub(crate) use feedback::*;
pub use fork::*;
pub(crate) use gitlab_remote_status::*;
pub(crate) use gitlab_stack_status::*;
pub(crate) use gitlab_sync::*;
pub use pr_actions::*;
pub use pull_request::*;
pub use pull_request_record::*;
pub use pull_request_stack::*;
pub use push::*;
pub use readiness::*;
use reports::repository_summary;
pub use reports::*;
pub(crate) use request_retirement::*;
pub use review::*;
pub(crate) use stack_requests::*;
pub use status::*;
pub use sync::*;

#[cfg(test)]
mod tests;
