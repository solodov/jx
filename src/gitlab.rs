//! GitLab REST integration. Credentials are bound to one explicitly selected host.

mod merge_requests;
#[cfg(test)]
pub(crate) mod test_support;
mod transport;

pub(crate) use merge_requests::*;
