use super::*;
use crate::jj::fork_bases::cached_fork_bases;

/// Adapts the default log to a known fork without changing the repository's JJ settings.
pub(super) fn fork_log_settings(
    workspace: &Workspace,
    repo: &ReadonlyRepo,
) -> Result<Option<UserSettings>, JjError> {
    let settings = workspace.settings();
    let Some(bases) = cached_fork_bases(workspace, repo) else {
        return Ok(None);
    };
    let config = settings.config();
    if settings.get_string("revsets.log").map_err(log_error)? != "builtin_log()"
        || config.layers().iter().any(|layer| {
            layer.source != ConfigSource::Default
                && layer
                    .look_up_item(["revset-aliases", "builtin_log()"])
                    .is_ok_and(|item| item.is_some())
        })
    {
        return Ok(None);
    }
    let origin_id = |branch: &str| {
        repo.view()
            .get_remote_bookmark(
                RefName::new(branch).to_remote_symbol(RemoteName::new(ORIGIN_REMOTE_NAME)),
            )
            .target
            .as_normal()
            .map(CommitId::hex)
    };
    let (Some(default), Some(mirror)) = (origin_id(&bases.default), origin_id(&bases.mirror))
    else {
        return Ok(None);
    };
    let published = format!("{default} | {mirror}");
    let original_immutable_heads = settings
        .get_string(["revset-aliases", "immutable_heads()"])
        .map_err(log_error)?;
    let mut layer = ConfigLayer::empty(ConfigSource::CommandArg);
    layer
        .set_value(["revset-aliases", "trunk()"], default)
        .map_err(log_error)?;
    layer
        .set_value(
            ["revset-aliases", "immutable_heads()"],
            format!("({original_immutable_heads}) | {published}"),
        )
        .map_err(log_error)?;
    // The built-in log can include parents of local workspaces and stacks. Omit those
    // parents if already published, except for the two sync points and the active checkout.
    layer
        .set_value(
            ["revsets", "log"],
            format!("(builtin_log() ~ ::({published})) | {published} | present(@)"),
        )
        .map_err(log_error)?;
    let mut config = config.clone();
    config.add_layer(layer);
    settings
        .with_new_config(config)
        .map(Some)
        .map_err(log_error)
}
