//! Label glyphs at `/json/fonts/<font stack>/<range>.pbf`. A style may name a
//! stack, "Roboto Regular,Noto Sans Regular": the first font found serves the
//! range, the user's own fonts before the installed ones. A font found nowhere
//! is drawn with the installed Noto Sans of the same weight and slant, so the
//! labels keep the map's script instead of the browser's own font.

use super::Shared;
use crate::server::Server;
use axum::Router;
use axum::extract::Path;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use std::sync::Arc;

pub fn router() -> Router<Arc<Server>> {
    Router::new().route("/{stack}/{range}", get(glyphs))
}

async fn glyphs(server: Shared, Path((stack, range)): Path<(String, String)>) -> Response {
    if !is_range(&range) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let dirs = server.paths.font_dirs();
    for font in candidates(&stack) {
        for dir in &dirs {
            if let Ok(glyphs) = tokio::fs::read(dir.join(font).join(&range)).await {
                return ([(header::CONTENT_TYPE, "application/x-protobuf")], glyphs)
                    .into_response();
            }
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

/// `0-255.pbf` and the like; nothing that could leave the fonts folder.
fn is_range(range: &str) -> bool {
    range
        .strip_suffix(".pbf")
        .and_then(|span| span.split_once('-'))
        .is_some_and(|(from, to)| {
            [from, to]
                .iter()
                .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// The stack's fonts in order, then the Noto Sans standing in for its first.
fn candidates(stack: &str) -> Vec<&str> {
    let mut fonts: Vec<&str> = stack
        .split(',')
        .map(str::trim)
        .filter(|font| {
            !font.is_empty() && !font.contains(['/', '\\', ':']) && !font.starts_with('.')
        })
        .collect();
    if let Some(first) = fonts.first() {
        fonts.push(stand_in(first));
    }
    fonts
}

fn stand_in(font: &str) -> &'static str {
    if font.contains("Bold") {
        "Noto Sans Bold"
    } else if font.contains("Italic") {
        "Noto Sans Italic"
    } else {
        "Noto Sans Regular"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::testing::{call, fixture};
    use serde_json::Value;

    fn installed(font: &str) -> Vec<u8> {
        let share = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("share/fonts");
        std::fs::read(share.join(font).join("0-255.pbf")).unwrap()
    }

    #[tokio::test]
    async fn a_stack_is_served_by_its_first_font_found() {
        let f = fixture();
        let get = |uri: &'static str| call(&f.server, "GET", uri, Value::Null);
        let regular = installed("Noto Sans Regular");
        let condensed = installed("Roboto Condensed Regular");
        assert_ne!(regular, condensed);
        assert_eq!(
            get("/json/fonts/Roboto%20Condensed%20Regular,Noto%20Sans%20Regular/0-255.pbf").await,
            (StatusCode::OK, condensed)
        );
        assert_eq!(
            get("/json/fonts/No%20Such%20Font,Noto%20Sans%20Regular/0-255.pbf").await,
            (StatusCode::OK, regular.clone())
        );
    }

    #[tokio::test]
    async fn a_font_found_nowhere_is_drawn_with_noto_sans_of_its_weight() {
        let f = fixture();
        let get = |uri: &'static str| call(&f.server, "GET", uri, Value::Null);
        assert_eq!(
            get("/json/fonts/Noto%20Serif%20Regular/0-255.pbf").await,
            (StatusCode::OK, installed("Noto Sans Regular"))
        );
        assert_eq!(
            get("/json/fonts/Noto%20Sans%20Bold%20Italic/0-255.pbf").await,
            (StatusCode::OK, installed("Noto Sans Bold"))
        );
        assert_eq!(
            get("/json/fonts/Some%20Light%20Italic/0-255.pbf").await,
            (StatusCode::OK, installed("Noto Sans Italic"))
        );
    }

    #[tokio::test]
    async fn the_users_own_font_comes_first() {
        let f = fixture();
        let own = f.server.paths.font_dirs()[0].join("Noto Sans Regular");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("0-255.pbf"), b"own").unwrap();
        assert_eq!(
            call(
                &f.server,
                "GET",
                "/json/fonts/Noto%20Sans%20Regular/0-255.pbf",
                Value::Null
            )
            .await,
            (StatusCode::OK, b"own".to_vec())
        );
    }

    #[test]
    fn only_glyph_ranges_inside_the_fonts_folder_are_read() {
        assert!(is_range("0-255.pbf"));
        assert!(is_range("65280-65535.pbf"));
        for bad in ["0-255", "-255.pbf", "0-.pbf", "../0-255.pbf", "a-b.pbf"] {
            assert!(!is_range(bad), "{bad}");
        }
        assert_eq!(
            candidates("../x,C:x, Roboto Regular ,"),
            ["Roboto Regular", "Noto Sans Regular"]
        );
        assert!(candidates("").is_empty());
    }
}
