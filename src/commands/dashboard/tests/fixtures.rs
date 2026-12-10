use crate::domain::{PrActionContext, RequestRepository};

pub(in crate::commands) fn context(number: u64, repository: &str) -> PrActionContext {
    PrActionContext {
        repository: RequestRepository {
            host: "github.com".to_owned(),
            slug: repository.to_owned(),
        },
        repository_root: None,
        pr_number: number,
        pr_url: format!("https://github.com/{repository}/pull/{number}"),
        title: format!("Full title {number}"),
        branch: format!("feature-{number}"),
        base_branch: "main".to_owned(),
        head_oid: None,
        local_commit_id: None,
        state: crate::repository::PrActionState::Open,
        scope: crate::repository::PrActionScope::Mine,
        local_change_id: None,
    }
}
