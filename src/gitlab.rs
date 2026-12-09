//! GitLab.com API boundary for existing merge requests.

mod client;
mod feedback;
mod open_requests;
mod reviewers;
mod status;

pub(crate) use client::*;
pub(crate) use open_requests::*;
pub(crate) use reviewers::GitLabReviewer;
pub(crate) use status::*;
