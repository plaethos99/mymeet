// remote/tunnel.rs
//
// Cloudflare quick tunnel: runs the bundled cloudflared, which gives the
// local server a public https://<words>.trycloudflare.com address. No
// Cloudflare account is needed and cloudflared writes no files.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

const URL_TIMEOUT: Duration = Duration::from_secs(45);

/// cloudflared next to the app (portable/release), or in binaries/ (dev).
pub fn find_cloudflared() -> Option<PathBuf> {
    let triple_name = "cloudflared-x86_64-pc-windows-msvc.exe";
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("cloudflared.exe"));
            candidates.push(dir.join(triple_name));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("binaries").join(triple_name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Pull the public address out of a cloudflared log line.
pub fn extract_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '|' || c == '"')
        .unwrap_or(rest.len());
    let url = &rest[..end];
    url.ends_with(".trycloudflare.com").then(|| url.to_string())
}

pub struct Tunnel {
    pub url: String,
    child: Child,
}

impl Tunnel {
    /// Start a quick tunnel to `http://127.0.0.1:<port>` and wait for its address.
    pub async fn start(port: u16) -> Result<Tunnel, String> {
        let binary = find_cloudflared().ok_or("cloudflared.exe was not found next to MyMeeting.exe")?;
        let mut command = Command::new(&binary);
        command
            .args(["tunnel", "--no-autoupdate", "--url"])
            .arg(format!("http://127.0.0.1:{}", port))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            // No console window flashing up.
            command.creation_flags(0x0800_0000);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Could not start cloudflared: {}", e))?;

        let stderr = child.stderr.take().ok_or("cloudflared has no log output")?;
        let mut lines = BufReader::new(stderr).lines();
        let found = tokio::time::timeout(URL_TIMEOUT, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(url) = extract_url(&line) {
                    return Some(url);
                }
            }
            None
        })
        .await;

        let url = match found {
            Ok(Some(url)) => url,
            Ok(None) => return Err("cloudflared stopped before the link was ready".to_string()),
            Err(_) => return Err("Cloudflare did not give a link within 45 seconds; check the internet connection".to_string()),
        };

        // Keep draining the log so cloudflared never blocks on a full pipe.
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                if line.contains("ERR") {
                    log::warn!("cloudflared: {}", line);
                }
            }
        });
        log::info!("Remote access: tunnel ready at {}", url);
        Ok(Tunnel { url, child })
    }

    pub async fn stop(mut self) {
        let _ = self.child.kill().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_quick_tunnel_address_in_log_lines() {
        let line = "2026-10-08T11:46:12Z INF |  https://with-belts-bookstore-ranch.trycloudflare.com                  |";
        assert_eq!(
            extract_url(line).as_deref(),
            Some("https://with-belts-bookstore-ranch.trycloudflare.com")
        );
        assert_eq!(extract_url("INF Requesting new quick Tunnel on trycloudflare.com..."), None);
        assert_eq!(extract_url("see https://developers.cloudflare.com/docs for help"), None);
    }
}
