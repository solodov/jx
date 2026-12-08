use super::*;

#[test]
fn checks_the_actual_request_origin_before_adding_the_token() {
    let transport = Transport::new(
        "https://gitlab.company.test/api/v4/".parse().unwrap(),
        "secret",
    )
    .unwrap();
    for url in [
        "https://elsewhere.test/api/v4/next",
        "https://gitlab.company.test:444/api/v4/next",
        "http://gitlab.company.test/api/v4/next",
        "https://gitlab.company.test/outside-api",
    ] {
        let result = transport.rest(http::Request::builder().uri(url), Vec::new());
        assert!(
            matches!(
                result,
                Err(ApiError::Client {
                    source: TransportError::WrongOrigin
                })
            ),
            "{url}: {result:?}"
        );
    }
}
