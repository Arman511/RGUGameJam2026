use askama::Template;
use axum::{
    Router,
    extract::OriginalUri,
    http::{HeaderMap, Uri},
    response::Html,
    routing::get,
};

use crate::AppState;

#[derive(Template)]
#[template(path = "index.html")]
struct IndexTemplate {
    page_title: &'static str,
    page_description: &'static str,
    canonical_url: String,
    icon_url: String,
}

#[derive(Template)]
#[template(path = "register.html")]
struct RegisterTemplate {
    page_title: &'static str,
    page_description: &'static str,
    canonical_url: String,
    icon_url: String,
}

#[derive(Template)]
#[template(path = "download.html")]
struct DownloadTemplate {
    page_title: &'static str,
    page_description: &'static str,
    canonical_url: String,
    icon_url: String,
}

#[derive(Template)]
#[template(path = "privacy.html")]
struct PrivacyTemplate {
    page_title: &'static str,
    page_description: &'static str,
    canonical_url: String,
    icon_url: String,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(index))
        .route("/register", get(register))
        .route("/download", get(download))
        .route("/privacy", get(privacy))
}

async fn index(OriginalUri(uri): OriginalUri, headers: HeaderMap) -> Html<String> {
    let canonical_url = canonical_url(&headers, &uri);
    render(IndexTemplate {
        page_title: "Elemental Keep Leaderboard",
        page_description: "Live Elemental Keep player leaderboard.",
        icon_url: format!("{}/static/icon.png", base_url(&headers)),
        canonical_url,
    })
}

async fn register(OriginalUri(uri): OriginalUri, headers: HeaderMap) -> Html<String> {
    let canonical_url = canonical_url(&headers, &uri);
    render(RegisterTemplate {
        page_title: "Create an account · Elemental Keep",
        page_description: "Create an Elemental Keep account.",
        icon_url: format!("{}/static/icon.png", base_url(&headers)),
        canonical_url,
    })
}

async fn download(OriginalUri(uri): OriginalUri, headers: HeaderMap) -> Html<String> {
    let canonical_url = canonical_url(&headers, &uri);
    render(DownloadTemplate {
        page_title: "Download · Elemental Keep",
        page_description: "Download Elemental Keep and defend your garden from the elements.",
        icon_url: format!("{}/static/icon.png", base_url(&headers)),
        canonical_url,
    })
}

async fn privacy(OriginalUri(uri): OriginalUri, headers: HeaderMap) -> Html<String> {
    let canonical_url = canonical_url(&headers, &uri);
    render(PrivacyTemplate {
        page_title: "Privacy policy · Elemental Keep",
        page_description: "Learn what information Elemental Keep processes and how to make a privacy request.",
        icon_url: format!("{}/static/icon.png", base_url(&headers)),
        canonical_url,
    })
}

fn render(template: impl Template) -> Html<String> {
    Html(
        template
            .render()
            .expect("compile-time HTML templates should always render"),
    )
}

fn canonical_url(headers: &HeaderMap, uri: &Uri) -> String {
    format!(
        "{}{}",
        base_url(headers),
        uri.path_and_query().map_or("", |value| value.as_str())
    )
}

fn base_url(headers: &HeaderMap) -> String {
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("http")
        .split(',')
        .next()
        .unwrap_or("http")
        .trim();
    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get("host"))
        .and_then(|value| value.to_str().ok())
        .unwrap_or("localhost");
    format!(
        "{scheme}://{}",
        host.split(',').next().unwrap_or(host).trim()
    )
}
