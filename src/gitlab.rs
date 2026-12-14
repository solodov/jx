//! GitLab.com API boundary for existing merge requests.

mod client;
mod feedback;
mod open_requests;
mod readiness;
mod remote_status;
mod retirement;
mod review_inbox;
mod reviewers;
mod status;

pub(crate) use client::*;
pub(crate) use open_requests::*;
pub(crate) use remote_status::GitLabRemoteStatusApi;
#[cfg(test)]
pub(crate) use review_inbox::GitLabReviewViewer;
pub(crate) use review_inbox::{is_review_project_slug, GitLabIncomingReview, GitLabReviewInbox};
pub(crate) use reviewers::GitLabReviewer;
pub(crate) use status::*;
