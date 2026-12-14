//! Users and login (new in the Rust server). The session is a cookie, so the
//! UI's requests carry it without changes to its HTTP code.
//!
//! - GET  /auth/state          `{ setup, user }`: setup is true until the first user exists
//! - POST /auth/setup          `{ name, password }`: the first user, an admin; logs in
//! - POST /auth/login          `{ name, password }`
//! - POST /auth/logout
//! - POST /auth/password       `{ password, newPassword }`
//! - GET  /auth/users          admin: the user list
//! - POST /auth/users/add      admin: `{ name, password, admin }`
//! - POST /auth/users/delete   admin: `{ ID }`, not oneself

use super::{Shared, answer};
use crate::server::Server;
use crate::users::{Password, User, UserError, UserName, UsersHandler};
use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

const COOKIE: &str = "maptorium_session";
/// A session lasts until logout; the cookie is kept for a year.
const COOKIE_AGE: u32 = 365 * 24 * 3600;

pub fn router() -> Router<Arc<Server>> {
    Router::new()
        .route("/state", get(state))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/password", post(password))
        .route("/users", get(users))
        .route("/users/add", post(add_user))
        .route("/users/delete", post(delete_user))
}

/// The logged-in user; a request without a valid session gets 401.
pub struct CurrentUser(pub User);

/// The logged-in user, who must be an admin; others get 403.
pub struct Admin(pub User);

impl FromRequestParts<Arc<Server>> for CurrentUser {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, server: &Arc<Server>) -> Result<Self, Response> {
        session_token(&parts.headers)
            .and_then(|token| server.users.session_user(token))
            .map(CurrentUser)
            .ok_or_else(|| refuse(StatusCode::UNAUTHORIZED, "request.auth.required"))
    }
}

impl FromRequestParts<Arc<Server>> for Admin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, server: &Arc<Server>) -> Result<Self, Response> {
        let CurrentUser(user) = CurrentUser::from_request_parts(parts, server).await?;
        if user.admin {
            Ok(Admin(user))
        } else {
            Err(refuse(StatusCode::FORBIDDEN, "request.auth.admin_only"))
        }
    }
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, answer("error", message)).into_response()
}

/// The session token from the Cookie header.
pub fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|cookies| cookies.split(';'))
        .find_map(|cookie| cookie.trim().strip_prefix(COOKIE)?.strip_prefix('='))
        .filter(|token| !token.is_empty())
}

fn set_cookie(token: &str, max_age: u32) -> [(header::HeaderName, HeaderValue); 1] {
    let cookie = format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}");
    [(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).expect("cookie is ASCII"),
    )]
}

/// Starts a session for `user` and answers with it.
fn logged_in(server: &Server, user: User, message: &str) -> Response {
    match server.users.open_session(user.id) {
        Ok(token) => (
            set_cookie(&token, COOKIE_AGE),
            Json(json!({ "result": "success", "message": message, "data": user })),
        )
            .into_response(),
        Err(e) => {
            log::warn!("session: {e}");
            answer("error", "request.auth.failed").into_response()
        }
    }
}

/// Runs password hashing off the async runtime.
async fn blocking<T: Send + 'static>(
    server: &Arc<Server>,
    work: impl FnOnce(&UsersHandler) -> T + Send + 'static,
) -> T {
    let users = server.users.clone();
    tokio::task::spawn_blocking(move || work(&users))
        .await
        .expect("users task")
}

#[derive(Deserialize)]
struct Credentials {
    #[serde(default)]
    name: String,
    #[serde(default)]
    password: String,
}

async fn state(State(server): Shared, headers: HeaderMap) -> Json<Value> {
    let user = session_token(&headers).and_then(|token| server.users.session_user(token));
    match server.users.needs_setup() {
        Ok(setup) => super::data(json!({ "setup": setup, "user": user })),
        Err(e) => {
            log::warn!("users: {e}");
            answer("error", "request.auth.failed")
        }
    }
}

async fn setup(State(server): Shared, Json(body): Json<Credentials>) -> Response {
    let Some(name) = UserName::parse(&body.name) else {
        return answer("warning", "request.auth.name_invalid").into_response();
    };
    let Some(password) = Password::parse(&body.password) else {
        return answer("warning", "request.auth.password_invalid").into_response();
    };
    match blocking(&server, move |users| users.setup(&name, &password)).await {
        Ok(Some(user)) => {
            log::info!("First user {:?} was made; it is the admin.", user.name);
            logged_in(&server, user, "request.auth.setup.success")
        }
        Ok(None) => answer("error", "request.auth.setup.done").into_response(),
        Err(e) => failed(e).into_response(),
    }
}

async fn login(State(server): Shared, Json(body): Json<Credentials>) -> Response {
    match blocking(&server, move |users| {
        users.login(&body.name, &body.password)
    })
    .await
    {
        Ok(Some(user)) => logged_in(&server, user, "request.auth.login.success"),
        Ok(None) => answer("warning", "request.auth.login.wrong").into_response(),
        Err(e) => {
            log::warn!("login: {e}");
            answer("error", "request.auth.failed").into_response()
        }
    }
}

async fn logout(State(server): Shared, headers: HeaderMap) -> Response {
    if let Some(token) = session_token(&headers) {
        server.users.close_session(token);
    }
    (
        set_cookie("", 0),
        answer("success", "request.auth.logout.success"),
    )
        .into_response()
}

#[derive(Deserialize)]
struct PasswordChange {
    #[serde(default)]
    password: String,
    #[serde(default, rename = "newPassword")]
    new_password: String,
}

async fn password(
    State(server): Shared,
    CurrentUser(user): CurrentUser,
    Json(body): Json<PasswordChange>,
) -> Json<Value> {
    let Some(next) = Password::parse(&body.new_password) else {
        return answer("warning", "request.auth.password_invalid");
    };
    let changed = blocking(&server, move |users| {
        users.change_password(user.id, &body.password, &next)
    })
    .await;
    match changed {
        Ok(true) => answer("success", "request.auth.password.success"),
        Ok(false) => answer("warning", "request.auth.password.wrong"),
        Err(e) => failed(e),
    }
}

async fn users(State(server): Shared, _: Admin) -> Json<Value> {
    match server.users.list() {
        Ok(list) => super::data(list),
        Err(e) => {
            log::warn!("users: {e}");
            answer("error", "request.auth.failed")
        }
    }
}

#[derive(Deserialize)]
struct NewUser {
    #[serde(flatten)]
    credentials: Credentials,
    #[serde(default)]
    admin: bool,
}

async fn add_user(State(server): Shared, _: Admin, Json(body): Json<NewUser>) -> Json<Value> {
    let Some(name) = UserName::parse(&body.credentials.name) else {
        return answer("warning", "request.auth.name_invalid");
    };
    let Some(password) = Password::parse(&body.credentials.password) else {
        return answer("warning", "request.auth.password_invalid");
    };
    match blocking(&server, move |users| {
        users.add(&name, &password, body.admin)
    })
    .await
    {
        Ok(user) => Json(json!({
            "result": "success",
            "message": "request.auth.users.add.success",
            "data": user,
        })),
        Err(e) => failed(e),
    }
}

#[derive(Deserialize)]
struct UserId {
    #[serde(rename = "ID")]
    id: i64,
}

async fn delete_user(
    State(server): Shared,
    Admin(admin): Admin,
    Json(body): Json<UserId>,
) -> Json<Value> {
    if body.id == admin.id {
        return answer("warning", "request.auth.users.delete.self");
    }
    match server.users.delete(body.id) {
        Ok(true) => answer("success", "request.auth.users.delete.success"),
        Ok(false) => answer("warning", "request.auth.users.delete.not_found"),
        Err(e) => {
            log::warn!("users: {e}");
            answer("error", "request.auth.failed")
        }
    }
}

fn failed(e: UserError) -> Json<Value> {
    match e {
        UserError::NameTaken => answer("warning", "request.auth.name_taken"),
        UserError::Failed(e) => {
            log::warn!("users: {e}");
            answer("error", "request.auth.failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::routes::testing::{call_with, fixture};
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    #[tokio::test]
    async fn setup_login_and_admin_rights() {
        let f = fixture();
        let s = &f.server;
        let (_, state, _) = call_with(s, "GET", "/auth/state", Value::Null, None).await;
        assert_eq!(state["data"], json!({ "setup": true, "user": null }));

        let creds = json!({ "name": "oleg", "password": "secret" });
        let (_, made, admin) = call_with(s, "POST", "/auth/setup", creds.clone(), None).await;
        assert_eq!(made["data"]["admin"], true);
        let admin = admin.expect("setup logs in");
        let (_, again, _) = call_with(s, "POST", "/auth/setup", creds, None).await;
        assert_eq!(again["message"], "request.auth.setup.done");

        let (_, state, _) = call_with(s, "GET", "/auth/state", Value::Null, Some(&admin)).await;
        assert_eq!(state["data"]["setup"], false);
        assert_eq!(state["data"]["user"]["name"], "oleg");

        let anna = json!({ "name": "anna", "password": "pass1", "admin": false });
        let (status, _, _) = call_with(s, "POST", "/auth/users/add", anna.clone(), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (_, added, _) =
            call_with(s, "POST", "/auth/users/add", anna.clone(), Some(&admin)).await;
        assert_eq!(added["data"]["name"], "anna");
        let (_, taken, _) = call_with(s, "POST", "/auth/users/add", anna, Some(&admin)).await;
        assert_eq!(taken["message"], "request.auth.name_taken");

        let wrong = json!({ "name": "anna", "password": "nope" });
        let (_, refused, none) = call_with(s, "POST", "/auth/login", wrong, None).await;
        assert_eq!((refused["result"].as_str(), none), (Some("warning"), None));
        let right = json!({ "name": "anna", "password": "pass1" });
        let (_, _, anna) = call_with(s, "POST", "/auth/login", right, None).await;
        let anna = anna.expect("login sets the cookie");
        let (status, _, _) = call_with(s, "GET", "/auth/users", Value::Null, Some(&anna)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (_, list, _) = call_with(s, "GET", "/auth/users", Value::Null, Some(&admin)).await;
        let anna_id = list["data"][0]["ID"].clone();
        let admin_id = list["data"][1]["ID"].clone();
        let (_, me, _) = call_with(
            s,
            "POST",
            "/auth/users/delete",
            json!({ "ID": admin_id }),
            Some(&admin),
        )
        .await;
        assert_eq!(me["message"], "request.auth.users.delete.self");
        call_with(
            s,
            "POST",
            "/auth/users/delete",
            json!({ "ID": anna_id }),
            Some(&admin),
        )
        .await;
        let (_, state, _) = call_with(s, "GET", "/auth/state", Value::Null, Some(&anna)).await;
        assert_eq!(
            state["data"]["user"],
            Value::Null,
            "a deleted user's session ends"
        );
    }

    #[tokio::test]
    async fn logout_ends_the_session_and_password_change_needs_the_old_one() {
        let f = fixture();
        let s = &f.server;
        let creds = json!({ "name": "oleg", "password": "secret" });
        let (_, _, cookie) = call_with(s, "POST", "/auth/setup", creds, None).await;
        let cookie = cookie.unwrap();

        let bad = json!({ "password": "wrong", "newPassword": "secret2" });
        let (_, refused, _) = call_with(s, "POST", "/auth/password", bad, Some(&cookie)).await;
        assert_eq!(refused["message"], "request.auth.password.wrong");
        let good = json!({ "password": "secret", "newPassword": "secret2" });
        let (_, changed, _) = call_with(s, "POST", "/auth/password", good, Some(&cookie)).await;
        assert_eq!(changed["result"], "success");

        let (_, _, cleared) =
            call_with(s, "POST", "/auth/logout", Value::Null, Some(&cookie)).await;
        assert_eq!(cleared.as_deref(), Some(""), "the cookie is cleared");
        let (_, state, _) = call_with(s, "GET", "/auth/state", Value::Null, Some(&cookie)).await;
        assert_eq!(state["data"]["user"], Value::Null);
        let login = json!({ "name": "oleg", "password": "secret2" });
        let (_, _, again) = call_with(s, "POST", "/auth/login", login, None).await;
        assert!(again.is_some_and(|token| !token.is_empty()));
    }
}
