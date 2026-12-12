//! GitLab.com API boundary for existing merge requests.

mod client;
mod feedback;
mod open_requests;
mod readiness;
mod retirement;
mod review_inbox;
mod reviewers;
mod status;

pub(crate) use client::*;
pub(crate) use open_requests::*;
#[cfg(test)]
pub(crate) use review_inbox::GitLabReviewViewer;
pub(crate) use review_inbox::{GitLabIncomingReview, GitLabReviewInbox};
pub(crate) use reviewers::GitLabReviewer;
pub(crate) use status::*;
