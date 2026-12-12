//! Facts needed to close a hosted request without affecting another branch.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequestRetirement {
    pub(crate) branch: String,
    pub(crate) head: String,
    pub(crate) open: bool,
    pub(crate) closed: bool,
    pub(crate) merged: bool,
    pub(crate) owned: bool,
    pub(crate) same_repository: bool,
}

impl RequestRetirement {
    /// Validates the live request against a bookmark retirement plan.
    pub(crate) fn check(&self, branch: &str, head: &str) -> Result<(), &'static str> {
        if !self.owned || !self.same_repository || self.branch != branch {
            Err("the request is not yours or does not use this repository's bookmark")
        } else if self.merged {
            Err("the request is already merged")
        } else if !self.open && !self.closed {
            Err("the request is not open or closed")
        } else if self.head != head {
            Err("the remote bookmark has moved; fetch and try again")
        } else {
            Ok(())
        }
    }
}
