//! GitLab.com API boundary for existing merge requests.

mod client;
mod open_requests;
mod status;

pub(crate) use client::*;
pub(crate) use open_requests::*;
pub(crate) use status::*;
