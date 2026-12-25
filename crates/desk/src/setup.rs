//! The page `asktap` opens when this computer isn't connected yet. It lives only until
//! you press Connect or Not now, listens on this computer only, and its address has a
//! secret in it, so another page or person can't press the button for you.
use crate::cli::{Plan, browse};
use crate::config::random_hex;
use crate::html;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use tokio::sync::oneshot;

/// How long the page waits for you.
const WAIT: Duration = Duration::from_secs(30 * 60);

enum Pick {
    Connect(oneshot::Sender<Result<String, String>>),
    Cancel,
}

struct Shared {
    secret: String,
    host: String,
    page: Mutex<String>,
    picks: Mutex<mpsc::Sender<Pick>>,
}

/// Show the plan in the browser and wait. `apply` runs on this thread when you press
/// Connect; it returns the address of the desk to go to next.
pub fn serve(plan: Plan, computer: &str, apply: impl Fn(&Plan) -> Result<String, String>) -> Result<(), String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| format!("could not open the setup page: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let secret = random_hex(16);
    let base = format!("/setup/{secret}");
    let (tx, rx) = mpsc::channel();
    let shared = Arc::new(Shared {
        secret,
        host: format!("127.0.0.1:{port}"),
        page: Mutex::new(html::setup(&plan, computer, &base, None)),
        picks: Mutex::new(tx),
    });
    let app = Router::new()
        .route("/setup/{secret}", get(show))
        .route("/setup/{secret}/connect", post(connect))
        .route("/setup/{secret}/cancel", post(cancel))
        .route("/style.css", get(|| async { ([(header::CONTENT_TYPE, "text/css")], html::CSS) }))
        .route("/icon.svg", get(|| async { ([(header::CONTENT_TYPE, "image/svg+xml")], crate::http::ICON) }))
        .with_state(shared.clone());
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        rt.block_on(async move {
            let l = tokio::net::TcpListener::from_std(listener).expect("a listener");
            let _ = axum::serve(l, app).await;
        });
    });
    let url = format!("http://127.0.0.1:{port}{base}");
    if browse(&url) {
        println!("AskTap opened a page in your browser. Connect there, or press Ctrl-C to stop.");
    } else {
        println!("Open this in your browser to connect AskTap, or press Ctrl-C to stop:\n{url}");
    }
    loop {
        match rx.recv_timeout(WAIT) {
            Ok(Pick::Connect(reply)) => {
                let done = apply(&plan);
                let ok = done.is_ok();
                if let Err(e) = &done {
                    *shared.page.lock().expect("page") = html::setup(&plan, computer, &base, Some(e));
                }
                let _ = reply.send(done);
                if ok {
                    std::thread::sleep(Duration::from_millis(500)); // let the browser get its answer
                    println!("✓ Connected. Your desk is open in the browser.");
                    return Ok(());
                }
            }
            Ok(Pick::Cancel) => {
                std::thread::sleep(Duration::from_millis(300));
                println!("Nothing was changed.");
                return Ok(());
            }
            Err(_) => return Err("nobody answered the setup page, so nothing was changed. Run `asktap` again, or `asktap connect`".into()),
        }
    }
}

/// Only this computer's own browser, at the address it was given, with the right secret.
fn allowed(s: &Shared, secret: &str, headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let origin = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok());
    host == s.host && origin.is_none_or(|o| o == format!("http://{}", s.host)) && secret == s.secret
}

async fn show(State(s): State<Arc<Shared>>, Path(secret): Path<String>, headers: HeaderMap) -> Response {
    if !allowed(&s, &secret, &headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    Html(s.page.lock().expect("page").clone()).into_response()
}

async fn connect(State(s): State<Arc<Shared>>, Path(secret): Path<String>, headers: HeaderMap) -> Response {
    if !allowed(&s, &secret, &headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (tx, rx) = oneshot::channel();
    if s.picks.lock().expect("picks").send(Pick::Connect(tx)).is_err() {
        return Html(html::setup_closed("This page is no longer in use")).into_response();
    }
    match rx.await {
        Ok(Ok(desk)) => Redirect::to(&desk).into_response(),
        _ => Redirect::to(&format!("/setup/{secret}")).into_response(),
    }
}

async fn cancel(State(s): State<Arc<Shared>>, Path(secret): Path<String>, headers: HeaderMap) -> Response {
    if !allowed(&s, &secret, &headers) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let _ = s.picks.lock().expect("picks").send(Pick::Cancel);
    Html(html::setup_closed("Nothing was changed")).into_response()
}
