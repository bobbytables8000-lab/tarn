//! "Now playing" page for an OBS browser source, served on this computer only.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use super::{stopped, Note, Report};
use crate::player::Player;

const ADDR: &str = "127.0.0.1:47802";
pub const URL: &str = "http://127.0.0.1:47802/";

const PAGE: &str = r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<title>Tarn now playing</title>
<style>
  body { margin: 0; background: transparent; font-family: system-ui, sans-serif; color: #f5f3f0; }
  main { display: none; align-items: center; gap: 14px; width: max-content; max-width: 560px; margin: 12px; padding: 12px 18px 12px 12px; border-radius: 12px; background: rgba(20, 19, 18, 0.88); }
  img { width: 72px; height: 72px; border-radius: 8px; object-fit: cover; }
  div { min-width: 0; }
  p { margin: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  #t { font-size: 22px; font-weight: 700; }
  #a { font-size: 17px; }
</style>
<main><img id="c" alt=""><div><p id="t"></p><p id="a"></p></div></main>
<script>
  async function tick() {
    try {
      const s = await (await fetch('/now.json', { cache: 'no-store' })).json();
      const box = document.querySelector('main');
      box.style.display = s.title && s.playing ? 'flex' : 'none';
      t.textContent = s.title || '';
      a.textContent = s.artist || '';
      c.hidden = !s.cover;
      if (s.cover && c.src !== s.cover) c.src = s.cover;
    } catch (e) {
      document.querySelector('main').style.display = 'none';
    }
    setTimeout(tick, 1000);
  }
  tick();
</script>
"#;

fn now_json(player: &Player) -> String {
    let s = player.snapshot();
    let t = s.track.as_ref();
    serde_json::json!({
        "title": t.map(|t| t.title.as_str()),
        "artist": t.map(|t| t.artists.join(", ")),
        "cover": t.and_then(|t| t.cover.as_deref()).filter(|c| c.starts_with("https://")),
        "playing": s.playing,
    })
    .to_string()
}

/// The request's path, if it is a GET made to this computer by name. Checking
/// `Host` keeps a web page from reading the track through DNS rebinding.
fn local_path(request: &str) -> Option<&str> {
    let mut lines = request.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?, first.next()?);
    let host = lines.find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("host")))?.1.trim();
    let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
    (method == "GET" && (host == "127.0.0.1" || host == "localhost")).then_some(path)
}

async fn serve(mut sock: TcpStream, player: Player) {
    let mut buf = [0u8; 4096];
    let mut len = 0;
    while len < buf.len() && !buf[..len].windows(4).any(|w| w == b"\r\n\r\n") {
        match tokio::time::timeout(std::time::Duration::from_secs(3), sock.read(&mut buf[len..])).await {
            Ok(Ok(n)) if n > 0 => len += n,
            _ => return,
        }
    }
    let (status, kind, body) = match local_path(&String::from_utf8_lossy(&buf[..len])) {
        Some("/") => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
        Some("/now.json") => ("200 OK", "application/json", now_json(&player)),
        _ => ("404 Not Found", "text/plain", "not found".to_string()),
    };
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = sock.write_all(head.as_bytes()).await;
    let _ = sock.write_all(body.as_bytes()).await;
}

pub(super) async fn run(player: Player, report: Report, mut stop: watch::Receiver<bool>) -> Result<(), String> {
    let listener = TcpListener::bind(ADDR).await.map_err(|e| e.to_string())?;
    report.set(Note::Working(String::new()));
    loop {
        tokio::select! {
            _ = stopped(&mut stop) => return Ok(()),
            accepted = listener.accept() => {
                let (sock, _) = accepted.map_err(|e| e.to_string())?;
                tauri::async_runtime::spawn(serve(sock, player.clone()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_only_local_hosts() {
        let get = |host: &str| format!("GET /now.json HTTP/1.1\r\nHost: {host}\r\n\r\n");
        assert_eq!(local_path(&get("127.0.0.1:47802")), Some("/now.json"));
        assert_eq!(local_path(&get("localhost:47802")), Some("/now.json"));
        assert_eq!(local_path(&get("evil.example:47802")), None);
        assert_eq!(local_path("POST / HTTP/1.1\r\nHost: localhost\r\n\r\n"), None);
    }
}
