use crate::repository::{ForgeRepository, LayoutProvider, RuntimeEnvironment};
use bytes::Bytes;
use gitlab::api::{ApiError, Client, RestClient};
use reqwest::{blocking, header, redirect::Policy, Url};
use std::time::Duration;
use thiserror::Error;

/// Supplies the GitLab SDK with an HTTPS transport bound to a single origin.
pub(super) struct Transport {
    client: blocking::Client,
    base: Url,
    token: header::HeaderValue,
}

#[derive(Debug, Error)]
pub(super) enum TransportError {
    #[error("Set JX_GITLAB_HOST to `{0}` to authorize GitLab API access for this instance")]
    UnconfiguredHost(String),
    #[error("Set JX_GITLAB_TOKEN to a GitLab API token for the configured host")]
    MissingToken,
    #[error("Invalid GitLab token header or instance URL")]
    InvalidConfiguration,
    #[error("GitLab API request left the configured instance")]
    WrongOrigin,
    #[error("GitLab returned HTTP {0}")]
    Status(http::StatusCode),
    #[error("GitLab API connection timed out")]
    Timeout,
    #[error("GitLab API communication failed")]
    Communication,
}

impl Transport {
    /// Binds the token to the explicitly approved host before any request is constructed.
    pub(super) fn for_repository(
        repository: &ForgeRepository,
        environment: &RuntimeEnvironment,
    ) -> Result<Self, TransportError> {
        let host = &repository.instance.host;
        if repository.instance.provider != LayoutProvider::GitLab
            || !environment
                .variable("JX_GITLAB_HOST")
                .is_some_and(|configured| configured.eq_ignore_ascii_case(host))
        {
            return Err(TransportError::UnconfiguredHost(host.clone()));
        }
        let token = environment
            .variable("JX_GITLAB_TOKEN")
            .filter(|value| !value.is_empty())
            .ok_or(TransportError::MissingToken)?;
        let base = Url::parse(&format!("https://{host}/api/v4/"))
            .map_err(|_| TransportError::InvalidConfiguration)?;
        if base.host_str() != Some(host.as_str())
            || !base.username().is_empty()
            || base.password().is_some()
            || base.path() != "/api/v4/"
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(TransportError::InvalidConfiguration);
        }
        Self::new(base, token)
    }

    pub(super) fn new(base: Url, token: &str) -> Result<Self, TransportError> {
        let mut token = header::HeaderValue::from_str(token)
            .map_err(|_| TransportError::InvalidConfiguration)?;
        token.set_sensitive(true);
        let client = blocking::Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(communication_error)?;
        Ok(Self {
            client,
            base,
            token,
        })
    }

    fn allows(&self, url: &Url) -> bool {
        url.origin() == self.base.origin()
            && url.path().starts_with(self.base.path())
            && url.username().is_empty()
            && url.password().is_none()
    }
}

impl RestClient for Transport {
    type Error = TransportError;

    fn rest_endpoint(&self, endpoint: &str) -> Result<Url, ApiError<Self::Error>> {
        Ok(self.base.join(endpoint)?)
    }
}

impl Client for Transport {
    fn rest(
        &self,
        request: http::request::Builder,
        body: Vec<u8>,
    ) -> Result<http::Response<Bytes>, ApiError<Self::Error>> {
        (|| {
            let request = request
                .body(body)
                .map_err(|_| TransportError::Communication)?;
            let mut request = blocking::Request::try_from(request).map_err(communication_error)?;
            // Pagination can take a URL from a response header; check again at the send boundary.
            if !self.allows(request.url()) {
                return Err(TransportError::WrongOrigin);
            }
            request
                .headers_mut()
                .insert("private-token", self.token.clone());
            let response = self.client.execute(request).map_err(communication_error)?;
            let status = response.status();
            if !status.is_success() {
                return Err(TransportError::Status(status));
            }
            let mut result = http::Response::builder().status(status);
            if let Some(headers) = result.headers_mut() {
                headers.clone_from(response.headers());
            }
            result
                .body(response.bytes().map_err(communication_error)?)
                .map_err(|_| TransportError::Communication)
        })()
        .map_err(ApiError::client)
    }
}

#[cfg(test)]
mod tests;

fn communication_error(error: reqwest::Error) -> TransportError {
    if error.is_timeout() {
        TransportError::Timeout
    } else {
        TransportError::Communication
    }
}
