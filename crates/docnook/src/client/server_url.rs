//! The address of the server: [`ServerUrl`], and the rules an address must meet before a
//! token is sent to it.

use std::fmt;
use std::net::IpAddr;

use reqwest::Url;
use thiserror::Error;

use super::failure::TransportError;

/// The base of the server's address, such as `https://docs.example.org/`.
///
/// What an address may be is decided here and nowhere else:
///
/// - the scheme is `https`, or `http` for a host that is the machine itself (`localhost`
///   or a loopback address), because a token sent in the clear over a network is
///   given to whoever listens;
/// - it has no user name and no password, no query and no fragment, because a secret in
///   an address ends up in logs and in `ps`, and a query would be lost when a path is
///   added to it;
/// - the path ends with `/`, so that the paths of the surface are added to it as they
///   are (`https://example.org/docnook` is the base `https://example.org/docnook/`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerUrl(Url);

/// Why an address is not one a token may be sent to.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum UrlError {
    /// The text is not an absolute URL. The error says nothing of the text, which can hold
    /// a secret.
    #[error("the server address is not an absolute URL")]
    NotAUrl,
    /// The scheme is neither `https` nor `http`.
    #[error("the server address must be an https URL")]
    Scheme,
    /// The address is `http` and its host is not this machine, so the token would cross a
    /// network in the clear.
    #[error("a server address that is not on this machine must be https")]
    NotSecure,
    /// The address has no host.
    #[error("the server address has no host")]
    NoHost,
    /// The address has a user name or a password.
    #[error("the server address must not carry a user name or a password")]
    Userinfo,
    /// The address has a query.
    #[error("the server address must not have a query")]
    Query,
    /// The address has a fragment.
    #[error("the server address must not have a fragment")]
    Fragment,
}

impl ServerUrl {
    /// The address the text names, with a path that ends with `/`.
    ///
    /// # Errors
    ///
    /// [`UrlError`] for text that is not an address a token may be sent to.
    pub fn parse(text: &str) -> Result<Self, UrlError> {
        let mut url = Url::parse(text.trim()).map_err(|_| UrlError::NotAUrl)?;
        if url.cannot_be_a_base() {
            return Err(UrlError::NotAUrl);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(UrlError::Userinfo);
        }
        if url.query().is_some() {
            return Err(UrlError::Query);
        }
        if url.fragment().is_some() {
            return Err(UrlError::Fragment);
        }
        let Some(host) = url.host_str() else {
            return Err(UrlError::NoHost);
        };
        match url.scheme() {
            "https" => {}
            "http" => {
                if !is_this_machine(host) {
                    return Err(UrlError::NotSecure);
                }
            }
            _ => return Err(UrlError::Scheme),
        }
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        Ok(Self(url))
    }

    /// The address, which ends with `/`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The address with the segments added to its path, each one as a single segment
    /// (a `/` inside a segment is written as `%2F`).
    pub(crate) fn join(&self, segments: &[&str]) -> Result<Url, TransportError> {
        let mut url = self.0.clone();
        url.path_segments_mut()
            .map_err(|()| TransportError::new("the server address cannot take a path"))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }
}

impl fmt::Display for ServerUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

/// Whether the host is this machine: `localhost` or a loopback address.
fn is_this_machine(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One table: the text, and what it is.
    #[test]
    fn what_an_address_may_be() {
        let accepted = [
            ("https://docs.example.org", "https://docs.example.org/"),
            ("https://docs.example.org/", "https://docs.example.org/"),
            (
                "https://docs.example.org/base",
                "https://docs.example.org/base/",
            ),
            (
                "  https://docs.example.org:8443/a/b/  ",
                "https://docs.example.org:8443/a/b/",
            ),
            ("http://127.0.0.1:8080", "http://127.0.0.1:8080/"),
            ("http://127.1.2.3/", "http://127.1.2.3/"),
            ("http://localhost:3000/x", "http://localhost:3000/x/"),
            ("http://LOCALHOST/", "http://localhost/"),
            ("http://[::1]:9/", "http://[::1]:9/"),
            ("https://127.0.0.1/", "https://127.0.0.1/"),
        ];
        for (text, expected) in accepted {
            assert_eq!(
                ServerUrl::parse(text).expect(text).as_str(),
                expected,
                "{text}"
            );
        }
        let refused = [
            ("", UrlError::NotAUrl),
            ("docs.example.org", UrlError::NotAUrl),
            ("not a url", UrlError::NotAUrl),
            ("mailto:someone@example.org", UrlError::NotAUrl),
            ("ftp://docs.example.org/", UrlError::Scheme),
            ("file:///etc/hosts", UrlError::NoHost),
            ("http://docs.example.org/", UrlError::NotSecure),
            ("http://192.0.2.1/", UrlError::NotSecure),
            ("http://localhost.example.org/", UrlError::NotSecure),
            ("http://[2001:db8::1]/", UrlError::NotSecure),
            ("https://user@docs.example.org/", UrlError::Userinfo),
            ("https://user:pass@docs.example.org/", UrlError::Userinfo),
            ("https://:pass@docs.example.org/", UrlError::Userinfo),
            ("https://docs.example.org/?token=x", UrlError::Query),
            ("https://docs.example.org/?", UrlError::Query),
            ("https://docs.example.org/#frag", UrlError::Fragment),
        ];
        for (text, expected) in refused {
            assert_eq!(ServerUrl::parse(text), Err(expected), "{text}");
        }
    }

    #[test]
    fn a_refusal_does_not_repeat_the_text() {
        let error = ServerUrl::parse("https://user:throwaway-secret@docs.example.org/")
            .expect_err("a user name");
        assert!(!error.to_string().contains("throwaway-secret"));
        assert!(!format!("{error:?}").contains("throwaway-secret"));
    }

    #[test]
    fn segments_are_added_to_the_path_one_each() {
        let base = ServerUrl::parse("https://docs.example.org/base").expect("an address");
        let url = base
            .join(&["v1", "documents", "sha256:ab/cd"])
            .expect("joined");
        assert_eq!(
            url.as_str(),
            "https://docs.example.org/base/v1/documents/sha256:ab%2Fcd"
        );
    }
}
