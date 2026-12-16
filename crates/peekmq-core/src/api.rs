//! A small Management HTTP API client shared by every read and action.

use serde::de::DeserializeOwned;

use crate::{ConnectionProfile, CoreError};

pub(crate) struct Api<'a> {
    http: reqwest::Client,
    endpoint: String,
    profile: &'a ConnectionProfile,
}

impl<'a> Api<'a> {
    pub(crate) fn new(profile: &'a ConnectionProfile) -> Result<Self, CoreError> {
        Ok(Self {
            http: reqwest::Client::new(),
            endpoint: profile.api_endpoint()?,
            profile,
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}/{path}", self.endpoint))
            .basic_auth(&self.profile.username, Some(&self.profile.password))
    }

    /// Sends a request and turns a non-2xx answer into the broker's own
    /// reason (`PRECONDITION_FAILED - …`), which is what the user needs to see.
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, CoreError> {
        let response = request
            .send()
            .await
            .map_err(|e| CoreError::Http(e.without_url().to_string()))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().await.unwrap_or_default();
        Err(CoreError::Http(broker_reason(status, &body)))
    }

    /// `GET {endpoint}/{path}`; `path` must already be percent-encoded.
    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, CoreError> {
        self.send(self.request(reqwest::Method::GET, path))
            .await?
            .json()
            .await
            .map_err(|e| CoreError::Http(e.without_url().to_string()))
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
            .map_err(|e| CoreError::Http(e.without_url().to_string()))?;
        match response.status() {
            reqwest::StatusCode::NOT_FOUND => Ok(None),
            s if s.is_success() => response
                .json()
                .await
                .map(Some)
                .map_err(|e| CoreError::Http(e.without_url().to_string())),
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
            .map_err(|e| CoreError::Http(e.without_url().to_string()))?;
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
            .map_err(|e| CoreError::Http(e.without_url().to_string()))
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
    use super::segment;

    #[test]
    fn encodes_path_segments() {
        assert_eq!(segment("/"), "%2F");
        assert_eq!(segment("orders.created"), "orders.created");
        assert_eq!(segment("a b#c"), "a%20b%23c");
        assert_eq!(segment("çağ"), "%C3%A7a%C4%9F");
    }
}
