//! HTTP routes (routes/), the same paths and answers as the old server, plus
//! the built web UI from the UI folder.
//!
//! Every JSON answer has the shape `{ result, message?, data? }`.

pub mod auth;
pub mod core;
pub mod fs;
pub mod gps;
pub mod job;
pub mod map;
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
    // Map styles and label fonts at the UI's old /json paths: the user's own
    // first, then the installed ones; other /json files are the UI's.
    let [own_fonts, installed_fonts] = server.paths.font_dirs();
    let fonts = ServeDir::new(own_fonts).fallback(ServeDir::new(installed_fonts));
    let [own_styles, installed_styles] = server.paths.style_dirs();
    let styles = ServeDir::new(own_styles).fallback(
        ServeDir::new(installed_styles).fallback(ServeDir::new(server.paths.ui.join("json"))),
    );
    // Logged-in users read and switch maps; changes check for an admin in
    // their handlers. Tiles stay open to other programs, as before.
    let logged_in = Router::new()
        .nest("/core", core::router())
        .nest("/gps", gps::router())
        .nest("/userStyles", user_styles::router())
        .nest("/job", job::router())
        .nest("/map", map::router())
        .route_layer(axum::middleware::from_extractor_with_state::<
            auth::CurrentUser,
            _,
        >(server.clone()));
    // The server's disks are for the admin alone.
    let admin = Router::new()
        .nest("/fs", fs::router())
        .route_layer(axum::middleware::from_extractor_with_state::<auth::Admin, _>(server.clone()));
    Router::new()
        .nest("/tile", tile::router())
        .merge(admin)
        .merge(logged_in)
        .nest("/auth", auth::router())
        .nest("/poi", poi::router())
        .nest_service("/json/fonts", fonts)
        .nest_service("/json", styles)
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
    use crate::users::{Password, UserName};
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

    impl Fixture {
        /// A new user's session token.
        pub fn session(&self, name: &str, admin: bool) -> String {
            let users = &self.server.users;
            let name = UserName::parse(name).unwrap();
            let user = users
                .add(&name, &Password::parse("secret").unwrap(), admin)
                .unwrap();
            users.open_session(user.id).unwrap()
        }
    }

    /// A session of an admin, made on first use.
    fn admin_session(server: &Arc<Server>) -> String {
        let users = &server.users;
        let admin = match users.list().unwrap().into_iter().find(|u| u.admin) {
            Some(admin) => admin,
            None => {
                let name = UserName::parse("test-admin").unwrap();
                let password = Password::parse("secret").unwrap();
                users.add(&name, &password, true).unwrap()
            }
        };
        users.open_session(admin.id).unwrap()
    }

    pub fn fixture() -> Fixture {
        let dir = std::env::temp_dir().join(format!("maptorium-http-{}", fastrand::u64(..)));
        let mut config = ServerConfig::default();
        config.paths.ui = Some(dir.join("ui"));
        config.paths.share = Some(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("share"));
        let paths = Paths::resolve(&dir, &config.paths);
        std::fs::create_dir_all(&paths.ui).unwrap();
        std::fs::write(paths.ui.join("index.html"), "<html>ui</html>").unwrap();
        crate::maps::seed(&paths.maps).unwrap();
        let user_config = UserConfigStore::open(paths.user_config(), &[]).unwrap();
        let server = Arc::new(Server::new(paths, &config, user_config).unwrap());
        server.reload_maps();
        Fixture { server, dir }
    }

    /// A request as an admin.
    pub async fn call(
        server: &Arc<Server>,
        method: &str,
        uri: &str,
        body: Value,
    ) -> (StatusCode, Vec<u8>) {
        let session = format!("maptorium_session={}", admin_session(server));
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, session)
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
        let (status, _) = call(&f.server, "GET", "/no/such/page", Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn styles_and_fonts_come_from_the_users_folder_then_the_installed_one() {
        let f = fixture();
        let get = |uri: &'static str| call(&f.server, "GET", uri, Value::Null);

        let (status, bytes) = get("/json/bright/style.json").await;
        assert_eq!(status, StatusCode::OK);
        let style: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(
            style["layers"]
                .as_array()
                .is_some_and(|layers| !layers.is_empty())
        );
        let (status, _) = get("/json/fonts/Noto%20Sans%20Regular/0-255.pbf").await;
        assert_eq!(status, StatusCode::OK);

        // The user's own copy wins; files only the UI has still come from it.
        let own = f.server.paths.maps.join("styles/bright");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("style.json"), r#"{"layers":[]}"#).unwrap();
        let sprite = f.server.paths.ui.join("json/sprite");
        std::fs::create_dir_all(&sprite).unwrap();
        std::fs::write(sprite.join("sprite.json"), "{}").unwrap();
        assert_eq!(get("/json/bright/style.json").await.1, br#"{"layers":[]}"#);
        assert_eq!(
            get("/json/sprite/sprite.json").await,
            (StatusCode::OK, b"{}".to_vec())
        );
        assert_eq!(
            get("/json/nosuch/style.json").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(get("/json/../server.json").await.0, StatusCode::NOT_FOUND);
    }
}
