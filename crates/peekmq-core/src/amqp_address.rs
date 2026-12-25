//! Where the AMQP listener is: on the Management API's host by default, or
//! wherever the user says, for other ports, tunnels and proxies.

use std::fmt;

use lapin::uri::{AMQPAuthority, AMQPScheme, AMQPUri, AMQPUserInfo};

use crate::{ConnectionProfile, CoreError};

/// The host and port AMQP connections go to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmqpAddress {
    pub tls: bool,
    /// Without brackets when it is an IPv6 address.
    pub host: String,
    pub port: u16,
}

impl fmt::Display for AmqpAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = if self.tls { "amqps" } else { "amqp" };
        match self.host.contains(':') {
            true => write!(f, "{scheme}://[{}]:{}", self.host, self.port),
            false => write!(f, "{scheme}://{}:{}", self.host, self.port),
        }
    }
}

impl ConnectionProfile {
    /// Reads [`ConnectionProfile::amqp`]: `5673`, `host`, `host:5673` or
    /// `amqps://host:5671`. What it leaves out comes from the Management
    /// address: its host, and TLS when that is on https.
    pub fn amqp_address(&self) -> Result<AmqpAddress, CoreError> {
        let endpoint = self.api_endpoint()?;
        let (scheme, rest) = endpoint.split_once("://").unwrap_or(("http", &endpoint));
        let authority = rest.split('/').next().unwrap_or("");
        let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let (host, _) = split_port(authority).ok_or(CoreError::EmptyUrl)?;
        let mut tls = scheme == "https";
        let mut host = host.to_string();
        let mut port = None;

        let mut typed = self.amqp.trim();
        if let Some((scheme, rest)) = typed.split_once("://") {
            tls = match scheme.to_ascii_lowercase().as_str() {
                "amqp" => false,
                "amqps" => true,
                _ => return Err(CoreError::AmqpAddress),
            };
            typed = rest.trim_end_matches('/');
            if typed.is_empty() {
                return Err(CoreError::AmqpAddress);
            }
        }
        if !typed.is_empty() {
            if typed.bytes().all(|b| b.is_ascii_digit()) {
                port = Some(parse_port(typed).ok_or(CoreError::AmqpAddress)?);
            } else {
                let (typed_host, typed_port) = split_port(typed).ok_or(CoreError::AmqpAddress)?;
                host = typed_host.to_string();
                port = typed_port;
            }
        }
        if host.is_empty() {
            return Err(CoreError::EmptyUrl);
        }
        Ok(AmqpAddress {
            tls,
            host,
            port: port.unwrap_or(if tls { 5671 } else { 5672 }),
        })
    }
}

fn parse_port(text: &str) -> Option<u16> {
    text.parse().ok().filter(|port| *port > 0)
}

/// `host`, `host:port`, `[::1]` or `[::1]:port`. `None` for anything else,
/// such as credentials, which have fields of their own, or a path.
fn split_port(authority: &str) -> Option<(&str, Option<u16>)> {
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (host, rest) = v6.split_once(']')?;
        match rest {
            "" => (host, None),
            _ => (host, Some(rest.strip_prefix(':')?)),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty() || host.contains(|c: char| c.is_whitespace() || "@/?#".contains(c)) {
        return None;
    }
    match port {
        None => Some((host, None)),
        Some(port) => Some((host, Some(parse_port(port)?))),
    }
}

/// The full AMQP address with the profile's credentials.
pub fn amqp_uri(profile: &ConnectionProfile, vhost: &str) -> Result<AMQPUri, CoreError> {
    let AmqpAddress { tls, host, port } = profile.amqp_address()?;
    Ok(AMQPUri {
        scheme: if tls {
            AMQPScheme::AMQPS
        } else {
            AMQPScheme::AMQP
        },
        authority: AMQPAuthority {
            userinfo: AMQPUserInfo {
                username: profile.username.clone(),
                password: profile.password.clone(),
            },
            host,
            port,
        },
        vhost: vhost.to_string(),
        query: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(url: &str, amqp: &str) -> Result<String, CoreError> {
        let profile = ConnectionProfile {
            url: url.into(),
            amqp: amqp.into(),
            ..ConnectionProfile::local_default()
        };
        profile.amqp_address().map(|a| a.to_string())
    }

    #[test]
    fn follows_the_management_address_when_left_empty() {
        for (url, expected) in [
            ("localhost:15672", "amqp://localhost:5672"),
            ("https://mq.example.com", "amqps://mq.example.com:5671"),
            ("http://[::1]:15672", "amqp://[::1]:5672"),
            ("http://mq.local/rabbit", "amqp://mq.local:5672"),
        ] {
            assert_eq!(address(url, " ").unwrap(), expected);
        }
    }

    #[test]
    fn takes_a_port_a_host_or_both() {
        let url = "https://mq.example.com";
        for (amqp, expected) in [
            ("5673", "amqps://mq.example.com:5673"),
            ("amqp://5673", "amqp://mq.example.com:5673"),
            ("node1", "amqps://node1:5671"),
            (" localhost:5673 ", "amqps://localhost:5673"),
            ("amqp://localhost", "amqp://localhost:5672"),
            ("AMQP://localhost:5673/", "amqp://localhost:5673"),
            ("[::1]:5673", "amqps://[::1]:5673"),
        ] {
            assert_eq!(address(url, amqp).unwrap(), expected, "{amqp}");
        }
    }

    #[test]
    fn refuses_what_is_not_an_address() {
        for amqp in [
            "0",
            "65536",
            "host:",
            "host:x",
            ":5672",
            "::1",
            "http://host:5672",
            "amqp://",
            "amqp://user:secret@host:5672",
            "host/vhost",
            "my host",
        ] {
            let refused = address("localhost", amqp);
            assert!(matches!(refused, Err(CoreError::AmqpAddress)), "{amqp}");
        }
    }

    #[test]
    fn the_uri_carries_the_credentials_and_the_vhost() {
        let uri = amqp_uri(&ConnectionProfile::local_default(), "orders").unwrap();
        assert_eq!(uri.authority.userinfo.username, "guest");
        assert_eq!(uri.authority.port, 5672);
        assert_eq!(uri.vhost, "orders");
    }
}
