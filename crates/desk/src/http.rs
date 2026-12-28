//! The desk's pages and API.
//!
//! Every request needs the desk key (programs) or a cookie from a one-time link (browsers).
//! The Host check stops other websites from reaching the desk through your browser.
use crate::config::{Config, random_hex};
use crate::html;
use crate::store::{Ask, Refused, State, Store};
use asktap_connector::fsx::{self, now_ms};
use axum::extract::{Form, Json, Path, Query, Request, State as Ax};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Router, extract::DefaultBodyLimit};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const COOKIE: &str = "asktap";
const LINK_MS: u64 = 10 * 60_000;
const MAX_WAIT_S: u64 = 55;

pub struct Desk {
    pub store: Arc<Store>,
    pub config: Config,
    token: String,
    /// Browsers let in, as hashes. A leaked state folder doesn't let anyone in.
    browsers: Mutex<Vec<String>>,
    browsers_file: PathBuf,
    links: Mutex<Vec<(String, u64)>>,
}

type App = Arc<Desk>;

impl Desk {
    pub fn new(store: Arc<Store>, config: Config, token: String, dir: PathBuf) -> Arc<Self> {
        let browsers_file = dir.join("browsers.json");
        let browsers = Mutex::new(fsx::read_json(&browsers_file).unwrap_or_default());
        Arc::new(Self { store, config, token, browsers, browsers_file, links: Mutex::default() })
    }

    fn browser(&self, h: &HeaderMap) -> bool {
        let Some(c) = h.get(header::COOKIE).and_then(|v| v.to_str().ok()) else { return false };
        let Some(v) = c.split(';').find_map(|p| p.trim().strip_prefix("asktap=")) else { return false };
        let hash = fsx::sha256(v.as_bytes());
        self.browsers.lock().unwrap().contains(&hash)
    }

    fn program(&self, h: &HeaderMap) -> bool {
        // Comparing hashes keeps the time taken from telling anything about the key.
        h.get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| fsx::sha256(t.trim().as_bytes()) == fsx::sha256(self.token.as_bytes()))
    }

    fn host_ok(&self, h: &HeaderMap) -> bool {
        let Some(host) = h.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
        let name =
            if let Some(v6) = host.strip_prefix('[') { v6.split(']').next().unwrap_or("") } else { host.split(':').next().unwrap_or("") };
        name == "localhost" || name.parse::<IpAddr>().is_ok() || self.config.hosts.iter().any(|x| x.eq_ignore_ascii_case(name))
    }
}

pub fn router(desk: Arc<Desk>) -> Router {
    Router::new()
        .route("/", get(list))
        .route("/ask/{id}", get(show).post(answer))
        .route("/ask/{id}/done", post(|a, i| close(a, i, State::Done)))
        .route("/ask/{id}/dismiss", post(|a, i| close(a, i, State::Dismissed)))
        .route("/api/asks", get(api_list).post(api_new))
        .route("/api/asks/{id}", get(api_get))
        .route("/api/asks/{id}/reply", post(api_reply))
        .route("/api/asks/{id}/close", post(api_close))
        .route("/api/ops/{id}", get(api_op))
        .route("/api/link", post(api_link))
        .layer(middleware::from_fn_with_state(desk.clone(), signed_in))
        // Open to anyone who can reach the desk:
        .route("/login", post(login))
        .route("/login/{code}", get(|Path(c): Path<String>| async move { Html(html::login(&c)) }))
        .route("/health", get(|| async { "asktap" }))
        .route("/style.css", get(|| async { ([(header::CONTENT_TYPE, "text/css")], html::CSS) }))
        .route("/icon.svg", get(|| async { ([(header::CONTENT_TYPE, "image/svg+xml")], ICON) }))
        .layer(middleware::from_fn_with_state(desk.clone(), guard))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .with_state(desk)
}

pub(crate) const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#111"/><circle cx="32" cy="32" r="12" fill="#D23A21"/></svg>"##;

/// For every request: right host, no cross-site posts, safe headers.
async fn guard(Ax(d): Ax<App>, req: Request, next: Next) -> Response {
    let h = req.headers();
    if !d.host_ok(h) {
        return (StatusCode::FORBIDDEN, "This desk doesn't answer to that name.").into_response();
    }
    if req.method() != Method::GET
        && let Some(origin) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok())
    {
        let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
        if origin.split("://").nth(1) != Some(host) {
            return (StatusCode::FORBIDDEN, "That came from another site.").into_response();
        }
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    for (k, v) in [
        (
            "content-security-policy",
            "default-src 'none'; style-src 'self'; img-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
        ("cache-control", "no-store"),
        ("referrer-policy", "same-origin"),
        ("x-content-type-options", "nosniff"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    res
}

async fn signed_in(Ax(d): Ax<App>, req: Request, next: Next) -> Response {
    if d.program(req.headers()) || d.browser(req.headers()) {
        return next.run(req).await;
    }
    if req.uri().path().starts_with("/api/") {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "missing or wrong key" }))).into_response();
    }
    let page = html::message(
        "This browser isn't connected.",
        "Run `asktap open` on the machine your agents run on. For a phone, run `asktap link` and open the link it prints.",
    );
    (StatusCode::UNAUTHORIZED, Html(page)).into_response()
}

#[derive(Deserialize)]
struct Login {
    code: String,
}

async fn login(Ax(d): Ax<App>, Form(f): Form<Login>) -> Response {
    let known = {
        let mut links = d.links.lock().unwrap();
        links.retain(|(_, until)| *until > now_ms());
        links.iter().position(|(c, _)| *c == f.code).map(|i| links.remove(i)).is_some()
    };
    if !known {
        tokio::time::sleep(Duration::from_millis(500)).await;
        return (
            StatusCode::FORBIDDEN,
            Html(html::message("This link has been used or is too old.", "Run `asktap open` again for a new one.")),
        )
            .into_response();
    }
    let secret = random_hex(24);
    {
        let mut b = d.browsers.lock().unwrap();
        b.push(fsx::sha256(secret.as_bytes()));
        if fsx::write_json(&d.browsers_file, &*b).is_err() {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    let cookie = format!("{COOKIE}={secret}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Strict");
    ([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response()
}

async fn list(Ax(d): Ax<App>) -> Html<String> {
    Html(html::list(&d.store.asks(), |id| d.store.last_op(id)))
}

async fn show(Ax(d): Ax<App>, Path(id): Path<String>) -> Response {
    page_for(&d, &id, None, StatusCode::OK)
}

fn page_for(d: &Desk, id: &str, note: Option<&str>, code: StatusCode) -> Response {
    match d.store.ask(id) {
        Some(a) => (code, Html(html::ask(&a, d.store.last_op(id).as_ref(), &random_hex(16), note))).into_response(),
        None => {
            (StatusCode::NOT_FOUND, Html(html::message("That question is gone.", "It was finished more than 30 days ago, or never here.")))
                .into_response()
        }
    }
}

#[derive(Deserialize)]
struct Reply {
    op: String,
    rev: u64,
    text: String,
    #[serde(default)]
    by: Option<String>,
}

fn explain(r: &Refused) -> (StatusCode, &'static str) {
    match r {
        Refused::NotFound => (StatusCode::NOT_FOUND, "That question is gone."),
        Refused::Stale => {
            (StatusCode::CONFLICT, "The agent asked something new while you were writing. Nothing was sent. Read the new question first.")
        }
        Refused::AlreadyAnswered => (StatusCode::CONFLICT, "You already answered this one."),
        Refused::Bad(m) => (StatusCode::BAD_REQUEST, m),
    }
}

async fn answer(Ax(d): Ax<App>, Path(id): Path<String>, Form(f): Form<Reply>) -> Response {
    match d.store.reply(&f.op, &id, f.rev, &f.text, "browser") {
        Ok(_) => Redirect::to(&format!("/ask/{id}")).into_response(),
        Err(r) => {
            let (code, why) = explain(&r);
            page_for(&d, &id, Some(why), code)
        }
    }
}

async fn close(Ax(d): Ax<App>, Path(id): Path<String>, to: State) -> Redirect {
    let _ = d.store.close(&id, to);
    Redirect::to("/")
}

#[derive(Deserialize)]
struct Wait {
    /// Return when something changed after this version, or after `wait` seconds.
    since: Option<u64>,
    #[serde(default)]
    wait: u64,
}

async fn api_list(Ax(d): Ax<App>, Query(q): Query<Wait>) -> Json<Value> {
    let mut rx = d.store.watch();
    if let Some(since) = q.since {
        let changed = async { while *rx.borrow_and_update() == since && rx.changed().await.is_ok() {} };
        let _ = tokio::time::timeout(Duration::from_secs(q.wait.min(MAX_WAIT_S)), changed).await;
    }
    let version = *rx.borrow();
    Json(json!({ "version": version, "asks": d.store.asks() }))
}

#[derive(Deserialize)]
struct New {
    text: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    project: String,
    /// Your own id for it. The same id again replaces the question.
    #[serde(default)]
    id: Option<String>,
    /// Answers to choose from. Your own words always work too.
    #[serde(default)]
    choices: Vec<String>,
}

fn refused(r: &Refused) -> Response {
    let (code, why) = explain(r);
    (code, Json(json!({ "error": why }))).into_response()
}

async fn api_new(Ax(d): Ax<App>, Json(n): Json<New>) -> Response {
    let id = n.id.unwrap_or_else(|| random_hex(8));
    match d.store.external(&id, n.from.as_deref().unwrap_or("Webhook"), &n.project, &n.text, n.choices) {
        Ok(a) => (StatusCode::CREATED, Json(json!({ "id": a.id, "rev": a.rev }))).into_response(),
        Err(r) => refused(&r),
    }
}

/// One ask. With `wait`, holds the request until it is answered or closed.
async fn api_get(Ax(d): Ax<App>, Path(id): Path<String>, Query(q): Query<Wait>) -> Response {
    let mut rx = d.store.watch();
    let open = |a: &Option<Ask>| a.as_ref().is_some_and(|a| a.state == State::Open);
    let settled = async { while open(&d.store.ask(&id)) && rx.changed().await.is_ok() {} };
    if q.wait > 0 {
        let _ = tokio::time::timeout(Duration::from_secs(q.wait.min(MAX_WAIT_S)), settled).await;
    }
    match d.store.ask(&id) {
        Some(a) => Json(a).into_response(),
        None => refused(&Refused::NotFound),
    }
}

async fn api_reply(Ax(d): Ax<App>, Path(id): Path<String>, Json(f): Json<Reply>) -> Response {
    let by: String = f.by.as_deref().unwrap_or("api").chars().take(60).collect();
    match d.store.reply(&f.op, &id, f.rev, &f.text, &by) {
        Ok(op) => (StatusCode::ACCEPTED, Json(op)).into_response(),
        Err(r) => refused(&r),
    }
}

#[derive(Deserialize)]
struct Close {
    #[serde(rename = "as")]
    to: State,
}

async fn api_close(Ax(d): Ax<App>, Path(id): Path<String>, Json(c): Json<Close>) -> Response {
    if !matches!(c.to, State::Done | State::Dismissed) {
        return refused(&Refused::Bad("use done or dismissed"));
    }
    match d.store.close(&id, c.to) {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(r) => refused(&r),
    }
}

async fn api_op(Ax(d): Ax<App>, Path(id): Path<String>) -> Response {
    d.store.op(&id).map_or_else(|| refused(&Refused::NotFound), |o| Json(o).into_response())
}

async fn api_link(Ax(d): Ax<App>) -> Json<Value> {
    let code = random_hex(16);
    d.links.lock().unwrap().push((code.clone(), now_ms() + LINK_MS));
    Json(json!({ "path": format!("/login/{code}") }))
}
