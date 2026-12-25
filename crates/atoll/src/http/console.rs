//! Public static assets only. Every data route still requires an explicit token.
use super::{App, Router, get};
use axum::{
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};

const POLICY: &str = "default-src 'none'; connect-src 'self'; script-src 'self'; style-src 'self' 'report-sample'; font-src data:; img-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
fn asset(kind: &'static str, content: &'static str) -> Response {
    let mut res = content.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(POLICY),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}
pub(super) fn routes() -> Router<App> {
    macro_rules! file {
        ($kind:literal,$path:literal) => {
            get(|| async { asset($kind, include_str!(concat!("../../../../", $path))) })
        };
    }
    Router::new()
        .route(
            "/",
            file!("text/html; charset=utf-8", "web/src/console.html"),
        )
        .route(
            "/console.js",
            file!("text/javascript; charset=utf-8", "web/embedded/console.js"),
        )
        .route(
            "/console.css",
            file!("text/css; charset=utf-8", "web/src/console.css"),
        )
        .route(
            "/fonts.css",
            file!("text/css; charset=utf-8", "web/embedded/fonts.css"),
        )
        .route(
            "/licenses.txt",
            file!("text/plain; charset=utf-8", "web/embedded/licenses.txt"),
        )
        .route("/logo.svg", file!("image/svg+xml", "design/logos/reef.svg"))
        .route("/mark.svg", file!("image/svg+xml", "design/marks/reef.svg"))
}
