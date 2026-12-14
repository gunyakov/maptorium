//! HTTP routes (routes/), the same paths and answers as the old server, plus
//! the built web UI from the UI folder.
//!
//! Every JSON answer has the shape `{ result, message?, data? }`.

pub mod auth;
pub mod core;
pub mod gps;
pub mod poi;
pub mod tile;
pub mod user_styles;

use crate::server::Server;
use axum::{Json, Router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower_http::services::ServeDir;

pub type Shared = axum::extract::State<Arc<Server>>;

pub fn router(server: Arc<Server>) -> Router {
    // The UI routes by URL hash, so a path it does not have is a real 404.
    let ui = ServeDir::new(&server.paths.ui);
    Router::new()
        .nest("/tile", tile::router())
        .nest("/core", core::router())
        .nest("/gps", gps::router())
        .nest("/userStyles", user_styles::router())
        .nest("/auth", auth::router())
        .nest("/poi", poi::router())
        .fallback_service(ui)
        .with_state(server)
}

pub fn answer(result: &str, message: &str) -> Json<Value> {
    Json(json!({ "result": result, "message": message }))
}

pub fn data(data: impl serde::Serialize) -> Json<Value> {
    Json(json!({ "result": "success", "data": data }))
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use crate::config::{Paths, ServerConfig, UserConfigStore};
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    pub struct Fixture {
        pub server: Arc<Server>,
        pub dir: std::path::PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    pub fn fixture() -> Fixture {
        let dir = std::env::temp_dir().join(format!("maptorium-http-{}", fastrand::u64(..)));
        let mut config = ServerConfig::default();
        config.paths.ui = Some(dir.join("ui"));
        let paths = Paths::resolve(&dir, &config.paths);
        std::fs::create_dir_all(&paths.ui).unwrap();
        std::fs::write(paths.ui.join("index.html"), "<html>ui</html>").unwrap();
        crate::maps::seed(&paths.maps).unwrap();
        let user_config = UserConfigStore::open(paths.user_config(), &[]).unwrap();
        let server = Arc::new(Server::new(paths, &config, user_config).unwrap());
        server.reload_maps();
        Fixture { server, dir }
    }

    pub async fn call(
        server: &Arc<Server>,
        method: &str,
        uri: &str,
        body: Value,
    ) -> (StatusCode, Vec<u8>) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = router(server.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, bytes.to_vec())
    }

    /// A request with an optional session cookie. Answers the status, the
    /// JSON body and the session cookie the answer sets, if any.
    pub async fn call_with(
        server: &Arc<Server>,
        method: &str,
        uri: &str,
        body: Value,
        session: Option<&str>,
    ) -> (StatusCode, Value, Option<String>) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(token) = session {
            request = request.header(
                header::COOKIE,
                format!("theme=dark; maptorium_session={token}"),
            );
        }
        let request = request.body(Body::from(body.to_string())).unwrap();
        let response = router(server.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("maptorium_session="))
            .map(|v| v.split(';').next().unwrap_or_default().to_owned());
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, json, cookie)
    }

    pub async fn call_json(server: &Arc<Server>, method: &str, uri: &str, body: Value) -> Value {
        let (_, bytes) = call(server, method, uri, body).await;
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn serves_the_ui_and_404_for_unknown_paths() {
        let f = fixture();
        let (status, bytes) = call(&f.server, "GET", "/", Value::Null).await;
        assert_eq!(
            (status, bytes),
            (StatusCode::OK, b"<html>ui</html>".to_vec())
        );
        let (status, _) = call(&f.server, "GET", "/job/list", Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
