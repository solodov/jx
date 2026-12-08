use super::*;

#[test]
fn reuses_clients_for_the_same_instance_and_credential_source() {
    let environment = RuntimeEnvironment::new(
        ".",
        [("JX_GITHUB_TOKEN", "test"), ("GH_TOKEN", "other")]
            .map(|(name, value)| (name.to_owned(), value.to_owned())),
    );
    let clients = RemoteStatusClients::default();
    let first = RoutedStatusReader {
        clients: &clients,
        environment: &environment,
        github_token_source: &TokenSource::Environment("JX_GITHUB_TOKEN"),
    };
    let second = RoutedStatusReader {
        github_token_source: &TokenSource::Environment("GH_TOKEN"),
        ..first
    };
    let instance = ForgeInstance {
        provider: LayoutProvider::GitHub,
        host: GITHUB_HOST.to_owned(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _runtime_guard = runtime.enter();

    let client = first.client_for(&instance).unwrap();
    assert!(Arc::ptr_eq(&client, &first.client_for(&instance).unwrap()));
    assert!(!Arc::ptr_eq(
        &client,
        &second.client_for(&instance).unwrap()
    ));
}

#[test]
fn rejects_an_unsupported_host_before_trying_github_credentials() {
    let environment = RuntimeEnvironment::new(".", []);
    let clients = RemoteStatusClients::default();
    let reader = RoutedStatusReader {
        clients: &clients,
        environment: &environment,
        github_token_source: &TokenSource::Missing,
    };
    let instance = ForgeInstance {
        provider: LayoutProvider::GitHub,
        host: "mirror.example.com".to_owned(),
    };

    assert!(
        matches!(reader.client_for(&instance), Err(WorkflowError::UnsupportedForgeInstance { host }) if host == instance.host)
    );
    assert!(clients.by_instance.lock().unwrap().is_empty());
}
