//! A small Management HTTP API client shared by every read and action.

use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::{ConnectionProfile, CoreError};

/// How long a connection attempt, over HTTP or AMQP, may take.
pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a read may take. A frozen broker keeps its sockets open and
/// never answers, so without this a poll would wait forever.
const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a change may take: importing definitions or deleting a large
/// queue is slow on a healthy broker.
const ACTION_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) struct Api<'a> {
    http: reqwest::Client,
    endpoint: String,
    read_timeout: Duration,
    profile: &'a ConnectionProfile,
}

impl<'a> Api<'a> {
    pub(crate) fn new(profile: &'a ConnectionProfile) -> Result<Self, CoreError> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|e| CoreError::Http(e.to_string()))?;
        Ok(Self {
            http,
            read_timeout: READ_TIMEOUT,
            endpoint: profile.api_endpoint()?,
            profile,
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let timeout = if method == reqwest::Method::GET {
            self.read_timeout
        } else {
            ACTION_TIMEOUT
        };
        self.http
            .request(method, format!("{}/{path}", self.endpoint))
            .timeout(timeout)
            .basic_auth(&self.profile.username, Some(&self.profile.password))
    }

    /// Sends a request and turns a non-2xx answer into the broker's own
    /// reason (`PRECONDITION_FAILED - …`), which is what the user needs to see.
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, CoreError> {
        let response = request.send().await.map_err(action_error)?;
        checked(response).await
    }

    /// `GET {endpoint}/{path}`; `path` must already be percent-encoded.
    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, CoreError> {
        let response = self
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .map_err(read_error)?;
        checked(response).await?.json().await.map_err(read_error)
    }

    /// `GET`, with the time the broker answered at (its `Date` header, in
    /// milliseconds since the Unix epoch).
    pub(crate) async fn get_dated<T: DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<(T, Option<u64>), CoreError> {
        let response = self
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .map_err(read_error)?;
        let response = checked(response).await?;
        let date = response
            .headers()
            .get(reqwest::header::DATE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| httpdate::parse_http_date(v).ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        Ok((response.json().await.map_err(read_error)?, date))
    }

    /// `GET`, with `None` on 404 (an endpoint older brokers do not have).
    pub(crate) async fn get_optional<T: DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<Option<T>, CoreError> {
        let response = self
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .map_err(read_error)?;
        match response.status() {
            reqwest::StatusCode::NOT_FOUND => Ok(None),
            s if s.is_success() => response.json().await.map(Some).map_err(read_error),
            s => {
                let body = response.text().await.unwrap_or_default();
                Err(CoreError::Http(broker_reason(s, &body)))
            }
        }
    }

    /// `true` when `GET path` answers 200, `false` on 404.
    pub(crate) async fn exists(&self, path: &str) -> Result<bool, CoreError> {
        let response = self
            .request(reqwest::Method::GET, path)
            .send()
            .await
            .map_err(read_error)?;
        match response.status() {
            s if s.is_success() => Ok(true),
            reqwest::StatusCode::NOT_FOUND => Ok(false),
            s => {
                let body = response.text().await.unwrap_or_default();
                Err(CoreError::Http(broker_reason(s, &body)))
            }
        }
    }

    pub(crate) async fn put_json(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<(), CoreError> {
        self.send(self.request(reqwest::Method::PUT, path).json(body))
            .await
            .map(drop)
    }

    /// `POST` a JSON body and decode the JSON answer.
    pub(crate) async fn post_json<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<T, CoreError> {
        self.send(self.request(reqwest::Method::POST, path).json(body))
            .await?
            .json()
            .await
            .map_err(action_error)
    }

    /// `POST` a JSON body when the answer carries nothing we need.
    pub(crate) async fn post(&self, path: &str, body: &serde_json::Value) -> Result<(), CoreError> {
        self.send(self.request(reqwest::Method::POST, path).json(body))
            .await
            .map(drop)
    }

    /// `DELETE` with an `X-Reason` header, which the broker passes on (used
    /// when closing a connection). Callers send printable ASCII only;
    /// control characters are dropped as a last guard.
    pub(crate) async fn delete_with_reason(
        &self,
        path: &str,
        reason: Option<&str>,
    ) -> Result<(), CoreError> {
        let mut request = self.request(reqwest::Method::DELETE, path);
        if let Some(reason) = reason {
            let clean: String = reason.chars().filter(|c| !c.is_control()).collect();
            if let Ok(value) = reqwest::header::HeaderValue::from_bytes(clean.as_bytes()) {
                request = request.header("X-Reason", value);
            }
        }
        self.send(request).await.map(drop)
    }

    pub(crate) async fn delete(&self, path: &str) -> Result<(), CoreError> {
        self.send(self.request(reqwest::Method::DELETE, path))
            .await
            .map(drop)
    }
}

/// A failed read. Never carries the URL, which could hold credentials.
fn read_error(error: reqwest::Error) -> CoreError {
    if error.is_timeout() {
        return CoreError::Timeout;
    }
    CoreError::Http(error.without_url().to_string())
}

/// A failed change. When no answer came the change may still have been made,
/// unless the broker was never reached.
fn action_error(error: reqwest::Error) -> CoreError {
    if error.is_timeout() && !error.is_connect() {
        return CoreError::ActionTimeout;
    }
    read_error(error)
}

/// Passes a 2xx answer on and turns any other into the broker's reason.
async fn checked(response: reqwest::Response) -> Result<reqwest::Response, CoreError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    Err(CoreError::Http(broker_reason(status, &body)))
}

/// The Management API answers errors as `{"error": "...", "reason": "..."}`.
fn broker_reason(status: reqwest::StatusCode, body: &str) -> String {
    let parsed: Option<serde_json::Value> = serde_json::from_str(body).ok();
    let reason = parsed
        .as_ref()
        .and_then(|v| v.get("reason").or_else(|| v.get("error")))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty());
    match reason {
        Some(reason) => format!("{reason} ({status})"),
        None => format!("request failed: {status}"),
    }
}

/// Percent-encodes one URL path segment (a vhost or a queue name).
///
/// Everything except RFC 3986 unreserved characters is encoded, so the
/// default vhost `/` becomes `%2F` and names with spaces or `#` stay intact.
pub(crate) fn segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Api, segment};
    use crate::{ConnectionProfile, CoreError};

    /// A broker that accepts connections and never answers.
    fn frozen_broker() -> (std::net::TcpListener, ConnectionProfile) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let profile = ConnectionProfile {
            url: format!("http://{}", listener.local_addr().unwrap()),
            ..ConnectionProfile::local_default()
        };
        (listener, profile)
    }

    #[tokio::test]
    async fn a_frozen_broker_times_out() {
        let (_listener, profile) = frozen_broker();
        let mut api = Api::new(&profile).unwrap();
        api.read_timeout = Duration::from_millis(100);
        let read = api.get::<serde_json::Value>("overview").await;
        assert!(matches!(read, Err(CoreError::Timeout)), "{read:?}");
        assert!(matches!(
            api.get_optional::<serde_json::Value>("overview").await,
            Err(CoreError::Timeout)
        ));
        assert!(matches!(
            api.exists("overview").await,
            Err(CoreError::Timeout)
        ));
    }

    #[tokio::test]
    async fn a_change_without_an_answer_is_told_apart() {
        let (_listener, profile) = frozen_broker();
        let api = Api::new(&profile).unwrap();
        let request = api
            .request(reqwest::Method::DELETE, "queues/%2F/q")
            .timeout(Duration::from_millis(100));
        let result = api.send(request).await;
        assert!(
            matches!(result, Err(CoreError::ActionTimeout)),
            "{result:?}"
        );
    }

    #[test]
    fn encodes_path_segments() {
        assert_eq!(segment("/"), "%2F");
        assert_eq!(segment("orders.created"), "orders.created");
        assert_eq!(segment("a b#c"), "a%20b%23c");
        assert_eq!(segment("çağ"), "%C3%A7a%C4%9F");
    }
}
