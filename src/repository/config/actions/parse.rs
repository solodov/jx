use super::*;

/// Parses one independent action set without flattening defaults into repository rules.
pub(in crate::repository::config) fn parse_pr_action_layer(
    file: &str,
    repo: Option<&toml::Value>,
    action_set: &str,
) -> Result<PrActionLayer, RepositoryError> {
    let Some(repo) = repo.and_then(toml::Value::as_table) else {
        return Ok(PrActionLayer::default());
    };
    let allow_local_refresh = action_set == "review_actions";
    let base = parse_actions(
        file,
        &format!("repo.{action_set}"),
        repo.get(action_set),
        allow_local_refresh,
    )?;
    let mut rules = Vec::new();
    if let Some(values) = repo.get("rules").and_then(toml::Value::as_array) {
        for (index, value) in values.iter().enumerate() {
            // The ordinary repo parser has already validated the enclosing rule and its pattern.
            let table = value.as_table().expect("validated repository rule");
            let actions = parse_actions(
                file,
                &format!("repo.rules[{index}].{action_set}"),
                table.get(action_set),
                allow_local_refresh,
            )?;
            if !actions.is_empty() {
                rules.push(PrActionRule {
                    repository: table["repo"]
                        .as_str()
                        .expect("validated repository pattern")
                        .trim()
                        .to_owned(),
                    actions,
                });
            }
        }
    }
    Ok(PrActionLayer { base, rules })
}

fn parse_actions(
    file: &str,
    key: &str,
    value: Option<&toml::Value>,
    allow_local_refresh: bool,
) -> Result<Vec<PrActionOverride>, RepositoryError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .ok_or_else(|| invalid(file, format!("`{key}` must be an array of tables")))?;
    let mut seen = BTreeSet::new();
    let mut actions = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let key = format!("{key}[{index}]");
        let table = value
            .as_table()
            .ok_or_else(|| invalid(file, format!("`{key}` must be a table")))?;
        for name in table.keys() {
            if !matches!(
                name.as_str(),
                "id" | "title" | "order" | "command" | "cwd" | "enabled" | "on_success" | "when"
            ) {
                return Err(RepositoryError::UnsupportedConfigKey {
                    file: file.to_owned(),
                    key: format!("{key}.{name}"),
                });
            }
        }
        let id = required_string(file, &key, table, "id")?;
        if !seen.insert(id.clone()) {
            return Err(invalid(
                file,
                format!("duplicate action id `{id}` in `{key}`"),
            ));
        }
        let enabled = table
            .get("enabled")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| invalid(file, format!("`{key}.enabled` must be a boolean")))
            })
            .transpose()?
            .unwrap_or(true);
        if !enabled {
            if table
                .keys()
                .any(|key| !matches!(key.as_str(), "id" | "enabled"))
            {
                return Err(invalid(
                    file,
                    format!("disabled action `{id}` accepts only `id` and `enabled`"),
                ));
            }
            actions.push(PrActionOverride::Disable(id));
            continue;
        }
        let title = required_string(file, &key, table, "title")?;
        let order = match table.get("order") {
            None => 0,
            Some(value) => value
                .as_integer()
                .ok_or_else(|| invalid(file, format!("`{key}.order` must be an integer")))?,
        };
        let command = table
            .get("command")
            .and_then(toml::Value::as_array)
            .ok_or_else(|| {
                invalid(
                    file,
                    format!("`{key}.command` must be a non-empty argument array"),
                )
            })?;
        let command = command
            .iter()
            .map(|value| {
                let arg = value.as_str().ok_or_else(|| {
                    invalid(file, format!("`{key}.command` arguments must be strings"))
                })?;
                if arg.contains('\0') {
                    return Err(invalid(
                        file,
                        format!("`{key}.command` cannot contain NUL bytes"),
                    ));
                }
                render_pr_action_argument(arg, |_| Ok(String::new()))
                    .map_err(|message| invalid(file, format!("`{key}.command`: {message}")))?;
                Ok(arg.to_owned())
            })
            .collect::<Result<Vec<_>, RepositoryError>>()?;
        if command
            .first()
            .is_none_or(|program| program.trim().is_empty())
        {
            return Err(invalid(
                file,
                format!("`{key}.command` must name an executable"),
            ));
        }
        let cwd = match table.get("cwd") {
            None => PrActionWorkingDirectory::Repository,
            Some(value) if value.as_str() == Some("repository") => {
                PrActionWorkingDirectory::Repository
            }
            Some(value) if value.as_str() == Some("caller") => PrActionWorkingDirectory::Caller,
            Some(_) => {
                return Err(invalid(
                    file,
                    format!("`{key}.cwd` must be `repository` or `caller`"),
                ))
            }
        };
        let on_success = match table.get("on_success") {
            None => PrActionOnSuccess::default(),
            Some(value) if value.as_str() == Some("refresh") => PrActionOnSuccess::Refresh,
            Some(value) if value.as_str() == Some("none") => PrActionOnSuccess::None,
            Some(value) if value.as_str() == Some("refresh-local") && allow_local_refresh => {
                PrActionOnSuccess::RefreshLocal
            }
            Some(_) => {
                return Err(invalid(
                    file,
                    format!("`{key}.on_success` must be `none`, `refresh`, or `refresh-local` for review actions"),
                ));
            }
        };
        actions.push(PrActionOverride::Define(PrAction {
            id,
            title,
            order,
            command,
            cwd,
            on_success,
            when: parse_action_condition(file, &key, table.get("when"))?,
        }));
    }
    Ok(actions)
}

fn parse_action_condition(
    file: &str,
    key: &str,
    value: Option<&toml::Value>,
) -> Result<PrActionCondition, RepositoryError> {
    let Some(value) = value else {
        return Ok(PrActionCondition::default());
    };
    let fields = value
        .as_table()
        .ok_or_else(|| invalid(file, format!("`{key}.when` must be a table")))?;
    let mut condition = PrActionCondition::default();
    for (name, value) in fields {
        match (name.as_str(), value.as_str()) {
            ("state", Some("draft")) => condition.state = Some(PrActionState::Draft),
            ("state", Some("ready")) => condition.state = Some(PrActionState::Open),
            ("state", Some("closed")) => condition.state = Some(PrActionState::Closed),
            ("state", Some("merged")) => condition.state = Some(PrActionState::Merged),
            ("state", _) => {
                return Err(invalid(
                    file,
                    format!("`{key}.when.state` must be `draft`, `ready`, `closed`, or `merged`"),
                ))
            }
            ("scope", Some("mine")) => condition.scope = Some(PrActionScope::Mine),
            ("scope", Some("everyone")) => condition.scope = Some(PrActionScope::Everyone),
            ("scope", Some("review")) => condition.scope = Some(PrActionScope::Review),
            ("scope", _) => {
                return Err(invalid(
                    file,
                    format!("`{key}.when.scope` must be `mine`, `everyone`, or `review`"),
                ))
            }
            _ => {
                return Err(RepositoryError::UnsupportedConfigKey {
                    file: file.to_owned(),
                    key: format!("{key}.when.{name}"),
                })
            }
        }
    }
    Ok(condition)
}

fn required_string(
    file: &str,
    key: &str,
    table: &toml::Table,
    field: &str,
) -> Result<String, RepositoryError> {
    table
        .get(field)
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| invalid(file, format!("`{key}.{field}` must be a non-empty string")))
}

fn invalid(file: &str, message: String) -> RepositoryError {
    RepositoryError::InvalidConfig {
        file: file.to_owned(),
        message,
    }
}
