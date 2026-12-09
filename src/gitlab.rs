//! GitLab.com API boundary for existing merge requests.

mod client;
mod status;
mod survey;

pub(crate) use client::*;
pub(crate) use status::*;
pub(crate) use survey::*;
