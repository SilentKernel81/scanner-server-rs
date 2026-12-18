//! Only the server's own pages may change things from a browser (legacy `server/access.py`).
//!
//! The session cookie is `SameSite=Lax`, which keeps other *sites* out, but a page served by
//! another program on the same machine or address (another port) counts as the same site and
//! would send it. So, as the old server did:
//! - a request that changes something (not GET / HEAD / OPTIONS) and says where it comes from
//!   (`Origin`) must come from the address it was sent to (`Host`; `X-Forwarded-Host` behind a
//!   proxy); `Origin: null` (a sandboxed frame, a file) is refused;
//! - an `/api/` request a browser marks `Sec-Fetch-Site: cross-site` is refused, whatever its
//!   method (it covers what browsers send without an Origin);
//! - the station socket (`/socket.io`) is refused to a page of another origin.
//!
//! Stations, the phone app and API-token clients send none of these headers: they pass. A link
//! to a share page followed from another site is a navigation (not `/api/`): it passes.
//! Not ported: legacy's check of the Host name itself (DNS rebinding); with logins and the
//! cookie bound to the server's own address, a rebinding page gets no session.

use axum::extract::Request;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

/// `host[:port]` of an Origin header (`scheme://host[:port]`), lower-cased.
fn origin_netloc(origin: &str) -> Option<String> {
    let rest = origin.split_once("://")?.1;
    let netloc = rest.split('/').next().unwrap_or("");
    (!netloc.is_empty()).then(|| netloc.to_ascii_lowercase())
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty())
}

/// Whether the request's Origin (present) is the address it was sent to.
fn same_origin(headers: &HeaderMap, origin: &str) -> bool {
    let Some(from) = origin_netloc(origin) else { return false };
    [header::HOST.as_str(), "x-forwarded-host"]
        .iter()
        .filter_map(|h| header_str(headers, h))
        .any(|host| host.split(',').next().unwrap_or("").trim().eq_ignore_ascii_case(&from))
}

/// Why a request is refused, if it is.
pub fn refusal(method: &Method, path: &str, headers: &HeaderMap) -> Option<&'static str> {
    let origin = header_str(headers, header::ORIGIN.as_str());
    let changes = !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
    let socket = path == "/socket.io" || path.starts_with("/socket.io/");
    if let Some(origin) = origin {
        if (changes || socket) && !same_origin(headers, origin) {
            return Some("Requests from other web pages are not accepted");
        }
    }
    if path.starts_with("/api/") && header_str(headers, "sec-fetch-site") == Some("cross-site") {
        return Some("Requests from other web pages are not accepted");
    }
    None
}

pub async fn reject_other_sites(req: Request, next: Next) -> Response {
    if let Some(text) = refusal(req.method(), req.uri().path(), req.headers()) {
        tracing::warn!("Refused {} {} from another page (Origin {:?})", req.method(), req.uri().path(), req.headers().get(header::ORIGIN));
        return (StatusCode::FORBIDDEN, Json(json!({ "success": false, "error": text, "message": text }))).into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(), v.parse().unwrap());
        }
        m
    }

    #[test]
    fn who_may_change_what() {
        let host = ("host", "192.168.51.23:5000");
        // The server's own page
        assert_eq!(refusal(&Method::POST, "/api/decks", &h(&[host, ("origin", "http://192.168.51.23:5000")])), None);
        assert_eq!(refusal(&Method::POST, "/api/decks", &h(&[host, ("origin", "HTTP://192.168.51.23:5000"), ("sec-fetch-site", "same-origin")])), None);
        // Another program on the same machine (another port): same site for the cookie, refused here
        assert!(refusal(&Method::POST, "/api/decks", &h(&[host, ("origin", "http://192.168.51.23:8080")])).is_some());
        assert!(refusal(&Method::DELETE, "/api/collection/1", &h(&[host, ("origin", "https://evil.example")])).is_some());
        assert!(refusal(&Method::POST, "/api/auth/login", &h(&[host, ("origin", "null")])).is_some());
        // No Origin (a station, the phone, an API token): passes
        assert_eq!(refusal(&Method::POST, "/api/stations/desk-1/captures", &h(&[host])), None);
        // A read from another site: only refused under /api/ when the browser says cross-site
        assert_eq!(refusal(&Method::GET, "/api/collection", &h(&[host, ("origin", "https://evil.example")])), None);
        assert!(refusal(&Method::GET, "/api/collection", &h(&[host, ("sec-fetch-site", "cross-site")])).is_some());
        assert_eq!(refusal(&Method::GET, "/share/abc", &h(&[host, ("sec-fetch-site", "cross-site")])), None, "a link to a share page");
        // The station socket: not to another page
        assert!(refusal(&Method::GET, "/socket.io/", &h(&[host, ("origin", "https://evil.example")])).is_some());
        assert_eq!(refusal(&Method::GET, "/socket.io/", &h(&[host])), None);
        // Behind a proxy that rewrites Host
        assert_eq!(
            refusal(&Method::POST, "/api/decks", &h(&[("host", "127.0.0.1:5000"), ("x-forwarded-host", "cards.home.lan"), ("origin", "https://cards.home.lan")])),
            None
        );
    }
}
