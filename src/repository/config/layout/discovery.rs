use super::*;

impl LayoutConfig {
    /// Plans bounded discovery paths; final identity checks still enforce rule precedence.
    pub(crate) fn discovery_paths(
        &self,
        environment: &RuntimeEnvironment,
    ) -> Result<Vec<LayoutDiscoveryPath>, RepositoryError> {
        let mut paths = Vec::new();
        for source in self.sources.values() {
            if let Some(path) = layout_discovery_path(
                source,
                &self.default_root,
                &self.default.path,
                (None, None),
                environment,
            )? {
                paths.push(path);
            }
            for rule in self.rules.iter().filter(|rule| rule.source == source.name) {
                if let Some(path) = layout_discovery_path(
                    source,
                    rule.root.as_deref().unwrap_or(&self.default_root),
                    rule.path.as_deref().unwrap_or(&self.default.path),
                    (rule.owner.as_deref(), rule.repo.as_deref()),
                    environment,
                )? {
                    paths.push(path);
                }
            }
        }
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

/// One primary-checkout pattern rooted in the configured layout.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LayoutDiscoveryPath {
    pub(crate) root: PathBuf,
    pub(crate) components: Vec<LayoutDiscoveryComponent>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LayoutDiscoveryComponent {
    Literal(String),
    Directory,
    Namespace,
}

impl LayoutDiscoveryComponent {
    /// Restricts subgroup traversal to valid repository path segments.
    pub(crate) fn is_namespace_segment(name: &std::ffi::OsStr) -> bool {
        name.to_str().is_some_and(is_valid_repo_component)
    }
}

fn layout_discovery_path(
    source: &LayoutSourceConfig,
    root: &str,
    template: &str,
    rule_identity: (Option<&str>, Option<&str>),
    environment: &RuntimeEnvironment,
) -> Result<Option<LayoutDiscoveryPath>, RepositoryError> {
    let root = resolve_config_root(root, environment)?;
    let Some(components) = template_path_components(template) else {
        return Ok(None);
    };
    use LayoutDiscoveryComponent::{Directory, Literal, Namespace};
    let components = components
        .into_iter()
        .flat_map(|component| match component.as_str() {
            "{source}" => vec![Literal(source.name.clone())],
            "{host}" => vec![Literal(source.host.clone())],
            "{owner}" => match rule_identity.0 {
                Some(owner) => owner
                    .split('/')
                    .map(|part| Literal(part.to_owned()))
                    .collect(),
                None if source.provider == LayoutProvider::GitLab => vec![Namespace],
                None => vec![Directory],
            },
            "{repo}" => vec![rule_identity
                .1
                .map_or(Directory, |repo| Literal(repo.to_owned()))],
            _ => vec![Literal(component)],
        })
        .collect();
    Ok(Some(LayoutDiscoveryPath { root, components }))
}
