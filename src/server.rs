use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use tower_http::trace::TraceLayer;

use crate::api;
use crate::state::AppState;

/// Embedded web UI — the binary is fully self-contained, no web/ dir needed.
fn asset(path: &str) -> Option<(&'static str, &'static str)> {
    Some(match path {
        "/" | "/index.html" => ("index.html", include_str!("../web/index.html")),
        "/project" | "/project.html" => ("project.html", include_str!("../web/project.html")),
        "/style.css" => ("style.css", include_str!("../web/style.css")),
        "/theme.js" => ("theme.js", include_str!("../web/theme.js")),
        "/maker.js" => ("maker.js", include_str!("../web/maker.js")),
        "/maker-project.js" => ("maker-project.js", include_str!("../web/maker-project.js")),
        _ => return None,
    })
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn static_asset(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    if let Some((name, body)) = asset(&path) {
        return (
            [
                (header::CONTENT_TYPE, content_type(name)),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            body,
        )
            .into_response();
    }
    next.run(req).await
}

pub fn router(state: AppState) -> Router {
    let body_limit = state.config.uploads.body_limit_bytes();
    let api_routes = Router::new()
        .route("/health", get(api::health::health))
        .route("/projects", get(api::projects::list).post(api::projects::create))
        .route("/projects/upload", post(api::projects::upload))
        .route("/projects/from-url", post(api::projects::from_url))
        .route("/resolve-url", post(api::projects::resolve_url))
        .route(
            "/projects/{id}",
            get(api::projects::get_one)
                .patch(api::projects::update_meta)
                .delete(api::projects::delete),
        )
        .route("/projects/{id}/files/{*path}", get(api::projects::get_file))
        .route(
            "/projects/{id}/export",
            get(api::projects::export_download).post(api::projects::export),
        )
        .route("/jobs", get(api::jobs::list))
        .route("/jobs/events", get(api::jobs::events))
        .route(
            "/jobs/{id}",
            get(api::jobs::get_one).delete(api::jobs::delete),
        )
        .route("/jobs/{id}/cancel", post(api::jobs::cancel))
        .route("/separation/capabilities", get(api::separation::capabilities))
        .route("/projects/{id}/separate", post(api::separation::separate))
        .route("/lyrics/providers", get(api::lyrics::providers_list))
        .route("/lyrics/lookup", post(api::lyrics::lookup))
        .route("/projects/{id}/lyrics", post(api::lyrics::save).delete(api::lyrics::remove))
        .route("/projects/{id}/transcribe", post(api::subtitles::transcribe))
        .route("/projects/{id}/subtitles", get(api::subtitles::export))
        .route("/projects/{id}/subtitles/as-lyrics", post(api::subtitles::as_lyrics))
        // uploads can be large (audio files / archives)
        .layer(DefaultBodyLimit::max(body_limit))
        .with_state(state.clone());

    Router::new()
        .nest("/api", api_routes)
        .fallback(|| async { (StatusCode::NOT_FOUND, "not found") })
        .layer(middleware::from_fn(static_asset))
        .layer(TraceLayer::new_for_http())
}
