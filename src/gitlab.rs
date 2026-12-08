//! GitLab.com API boundary for existing merge requests.

mod client;
mod status;

pub(crate) use client::*;
pub(crate) use status::*;
