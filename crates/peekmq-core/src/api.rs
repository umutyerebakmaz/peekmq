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

    /// `GET {endpoint}/{path}`; `path` must already be percent-encoded.
    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, CoreError> {
        let response = self
            .http
            .get(format!("{}/{path}", self.endpoint))
            .basic_auth(&self.profile.username, Some(&self.profile.password))
            .send()
            .await
            .map_err(|e| CoreError::Http(e.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(CoreError::Http(format!("request failed: {status}")));
        }
        response
            .json()
            .await
            .map_err(|e| CoreError::Http(e.without_url().to_string()))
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
