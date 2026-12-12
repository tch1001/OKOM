use crate::{
    controller::Layout,
    network::Links,
    shared::{MAX_PROFILE, Shared, Version},
};
use anyhow::Result;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode, body::Incoming, header, server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::Deserialize;
use std::{
    convert::Infallible,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore};

#[derive(Clone)]
struct Editor {
    shared: Shared,
    links: Links,
    authority: String,
    token: String,
    state: PathBuf,
}

#[derive(Deserialize)]
struct Edit {
    version: Version,
    layout: Layout,
}

pub async fn start(state: &Path, shared: Shared, links: Links) -> Result<()> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let authority = listener.local_addr()?.to_string();
    let token = iroh::SecretKey::generate().public().to_string();
    let url = format!("http://{authority}/{token}/");
    let temporary = state.join("layout-editor-url.txt.tmp");
    fs::write(&temporary, &url)?;
    fs::rename(temporary, state.join("layout-editor-url.txt"))?;
    let editor = Editor {
        shared,
        links,
        authority,
        token,
        state: state.to_owned(),
    };
    let clients = Arc::new(Semaphore::new(16));
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let Ok(permit) = clients.clone().try_acquire_owned() else {
                continue;
            };
            let editor = editor.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let service = service_fn(move |request| {
                    let editor = editor.clone();
                    async move { Ok::<_, Infallible>(editor.respond(request).await) }
                });
                let connection = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(Duration::from_secs(4))
                    .keep_alive(false)
                    .serve_connection(TokioIo::new(socket), service);
                let _ = tokio::time::timeout(Duration::from_secs(8), connection).await;
            });
        }
    });
    Ok(())
}

impl Editor {
    async fn respond(&self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|host| host.to_str().ok());
        let Some(path) = request
            .uri()
            .path()
            .strip_prefix(&format!("/{}/", self.token))
        else {
            return error(StatusCode::NOT_FOUND, "Page unavailable");
        };
        if host != Some(self.authority.as_str()) {
            return error(StatusCode::FORBIDDEN, "Invalid editor address");
        }
        match (request.method(), path) {
            (&Method::GET, "") => response(
                StatusCode::OK,
                "text/html; charset=utf-8",
                include_str!("../ui/layout.html"),
            ),
            (&Method::GET, "layout.css") => response(
                StatusCode::OK,
                "text/css; charset=utf-8",
                include_str!("../ui/layout.css"),
            ),
            (&Method::GET, "layout.js") => response(
                StatusCode::OK,
                "text/javascript; charset=utf-8",
                include_str!("../ui/layout.js"),
            ),
            (&Method::GET, "state") => self.state(),
            (&Method::PUT, "state") => {
                let origin = request
                    .headers()
                    .get(header::ORIGIN)
                    .and_then(|value| value.to_str().ok());
                if origin != Some(format!("http://{}", self.authority).as_str()) {
                    return error(StatusCode::FORBIDDEN, "Open the editor from the OKOM menu");
                }
                let Ok(body) = Limited::new(request.into_body(), MAX_PROFILE)
                    .collect()
                    .await
                else {
                    return error(StatusCode::BAD_REQUEST, "The layout could not be read");
                };
                let Ok(edit) = serde_json::from_slice::<Edit>(&body.to_bytes()) else {
                    return error(StatusCode::BAD_REQUEST, "The layout is invalid");
                };
                match self.shared.save(edit.version, edit.layout) {
                    Ok(Some(_)) => self.state(),
                    Ok(None) => error(
                        StatusCode::CONFLICT,
                        "The layout changed on another device. Reload the saved layout before editing again.",
                    ),
                    Err(failure) => error(StatusCode::BAD_REQUEST, &failure.to_string()),
                }
            }
            _ => error(StatusCode::NOT_FOUND, "Page unavailable"),
        }
    }

    fn state(&self) -> Response<Full<Bytes>> {
        let mut devices = self.links.devices();
        devices.insert(self.shared.home().to_owned(), self.shared.device().clone());
        let state = serde_json::json!({
            "profile": self.shared.profile(),
            "home": self.shared.home(),
            "leader": self.shared.leader(&self.links),
            "devices": devices,
            "swap_active": crate::swap::view_active(&self.state),
        });
        response(StatusCode::OK, "application/json", state.to_string())
    }
}

fn error(status: StatusCode, message: &str) -> Response<Full<Bytes>> {
    response(
        status,
        "application/json",
        serde_json::json!({ "error": message }).to_string(),
    )
}

fn response(status: StatusCode, media: &str, body: impl Into<Bytes>) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, media)
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
        .body(Full::new(body.into()))
        .expect("static editor headers")
}
