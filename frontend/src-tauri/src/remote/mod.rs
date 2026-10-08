// remote/mod.rs
//
// Remote access: lets a phone or another computer use MyMeeting through a
// Cloudflare quick tunnel. Off until the user starts it; every start makes a
// new link and a new token, and stopping (or quitting the app) ends both.

pub mod server;
pub mod tunnel;

use base64::Engine;
use rand::RngCore;
use serde::Serialize;
use tauri::AppHandle;
use tokio::sync::{oneshot, Mutex};

struct Session {
    local_url: String,
    public_url: Option<String>,
    token: String,
    shutdown: Option<oneshot::Sender<()>>,
    tunnel: Option<tunnel::Tunnel>,
}

static SESSION: Mutex<Option<Session>> = Mutex::const_new(None);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatus {
    pub running: bool,
    /// Public link including the token, e.g. https://x.trycloudflare.com/#t=...
    pub link: Option<String>,
    /// Same page on this PC, for checking it works.
    pub local_link: Option<String>,
    /// QR code of `link` as an SVG image, for scanning with a phone.
    pub qr_svg: Option<String>,
}

fn new_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The token goes in the `#fragment`, which browsers never send to a server,
/// so it doesn't appear in Cloudflare's or anyone's request logs.
fn link_with_token(base: &str, token: &str) -> String {
    format!("{}/#t={}", base.trim_end_matches('/'), token)
}

fn qr_svg(text: &str) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(
        code.render::<qrcode::render::svg::Color>()
            .min_dimensions(220, 220)
            .quiet_zone(true)
            .build(),
    )
}

fn status_of(session: Option<&Session>) -> RemoteStatus {
    match session {
        None => RemoteStatus { running: false, link: None, local_link: None, qr_svg: None },
        Some(s) => {
            let link = s.public_url.as_deref().map(|u| link_with_token(u, &s.token));
            RemoteStatus {
                running: true,
                qr_svg: link.as_deref().and_then(qr_svg),
                link,
                local_link: Some(link_with_token(&s.local_url, &s.token)),
            }
        }
    }
}

async fn stop_session(session: Session) {
    if let Some(shutdown) = session.shutdown {
        let _ = shutdown.send(());
    }
    if let Some(tunnel) = session.tunnel {
        tunnel.stop().await;
    }
    log::info!("Remote access stopped");
}

#[tauri::command]
pub async fn remote_status() -> Result<RemoteStatus, String> {
    Ok(status_of(SESSION.lock().await.as_ref()))
}

/// Start the local server and the Cloudflare tunnel. `public: false` only
/// starts the server on this PC (for testing the page).
#[tauri::command]
pub async fn remote_start(app: AppHandle, public: Option<bool>) -> Result<RemoteStatus, String> {
    let mut guard = SESSION.lock().await;
    if let Some(old) = guard.take() {
        stop_session(old).await;
    }

    let token = new_token();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("Could not start the remote access server: {}", e))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let router = server::router(server::Shared::new(app, token.clone()));
    tokio::spawn(async move {
        let served = axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await;
        if let Err(e) = served {
            log::error!("Remote access server stopped: {}", e);
        }
    });
    log::info!("Remote access server listening on 127.0.0.1:{}", port);

    let mut session = Session {
        local_url: format!("http://127.0.0.1:{}", port),
        public_url: None,
        token,
        shutdown: Some(shutdown_tx),
        tunnel: None,
    };
    if public.unwrap_or(true) {
        match tunnel::Tunnel::start(port).await {
            Ok(t) => {
                session.public_url = Some(t.url.clone());
                session.tunnel = Some(t);
            }
            Err(e) => {
                stop_session(session).await;
                return Err(e);
            }
        }
    }
    let status = status_of(Some(&session));
    *guard = Some(session);
    Ok(status)
}

#[tauri::command]
pub async fn remote_stop() -> Result<RemoteStatus, String> {
    if let Some(session) = SESSION.lock().await.take() {
        stop_session(session).await;
    }
    Ok(status_of(None))
}

/// Called when the app exits so cloudflared never outlives MyMeeting.
pub async fn shutdown() {
    if let Some(session) = SESSION.lock().await.take() {
        stop_session(session).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_long_random_and_url_safe() {
        let a = new_token();
        assert_eq!(a.len(), 43);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_ne!(a, new_token());
    }

    #[test]
    fn links_carry_the_token_in_the_fragment() {
        assert_eq!(link_with_token("https://a.trycloudflare.com/", "tok"), "https://a.trycloudflare.com/#t=tok");
        assert!(qr_svg("https://a.trycloudflare.com/#t=tok").unwrap().starts_with("<?xml"));
    }
}
