//! Lights that pulse with the bass: OpenRGB (its SDK server, protocol 0) and
//! WLED strips (UDP realtime). Both get their own look back when music stops.

use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::watch;

use super::{stopped, Note, Report};
use crate::player::Player;

pub(super) const OPENRGB: &str = "127.0.0.1:6742";
const TIMEOUT: Duration = Duration::from_secs(3);
const FRAME: Duration = Duration::from_millis(40);
/// Silence this long hands the lights back.
const IDLE: Duration = Duration::from_millis(1500);

/// One color for this moment: the hue drifts, the brightness is the bass.
fn color(seconds: f32, level: f32) -> [u8; 3] {
    let h = (seconds / 12.0).fract() * 6.0;
    let v = (0.06 + 0.94 * level.clamp(0.0, 1.0)) * 255.0;
    let x = v * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (v, x, 0.0),
        1 => (x, v, 0.0),
        2 => (0.0, v, x),
        3 => (0.0, x, v),
        4 => (x, 0.0, v),
        _ => (v, 0.0, x),
    };
    [r as u8, g as u8, b as u8]
}

// ---- WLED ------------------------------------------------------------------

/// LEDs one DNRGB datagram can carry.
const DNRGB_MAX: usize = 489;

/// DNRGB datagrams painting `count` LEDs; WLED goes back to its own effect two
/// seconds after the last one.
fn dnrgb(count: usize, rgb: [u8; 3]) -> impl Iterator<Item = Vec<u8>> {
    (0..count).step_by(DNRGB_MAX).map(move |start| {
        let mut p = vec![4, 2, (start >> 8) as u8, start as u8];
        for _ in start..count.min(start + DNRGB_MAX) {
            p.extend_from_slice(&rgb);
        }
        p
    })
}

pub(super) async fn wled(
    host: &str,
    http: reqwest::Client,
    player: Player,
    report: Report,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    let host = host.trim_start_matches("http://").trim_end_matches('/');
    let info: serde_json::Value = http
        .get(format!("http://{host}/json/info"))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let count = info["leds"]["count"].as_u64().filter(|n| (1..=10_000).contains(n)).ok_or("that address isn't a WLED strip")? as usize;
    let port = info["udpport"].as_u64().unwrap_or(21324) as u16;
    let name = host.split(':').next().unwrap_or(host);
    let socket = UdpSocket::bind("0.0.0.0:0").await.map_err(|e| e.to_string())?;
    socket.connect((name, port)).await.map_err(|e| e.to_string())?;
    report.set(Note::Working(format!("{count} LEDs")));

    let _tap = crate::viz::listen();
    let mut bass = crate::haptics::bass_follower(player);
    let started = Instant::now();
    let mut tick = tokio::time::interval(FRAME);
    loop {
        tokio::select! {
            _ = stopped(&mut stop) => return Ok(()),
            _ = tick.tick() => {
                let Some(level) = bass() else { continue };
                for packet in dnrgb(count, color(started.elapsed().as_secs_f32(), level)) {
                    socket.send(&packet).await.map_err(|e| e.to_string())?;
                }
            }
        }
    }
}

// ---- OpenRGB ---------------------------------------------------------------

const COUNT: u32 = 0;
const DATA: u32 = 1;
const NAME: u32 = 50;
const UPDATE_LEDS: u32 = 1050;
const CUSTOM_MODE: u32 = 1100;
const UPDATE_MODE: u32 = 1101;

async fn send(s: &mut TcpStream, device: u32, id: u32, data: &[u8]) -> Result<(), String> {
    let mut p = b"ORGB".to_vec();
    for v in [device, id, data.len() as u32] {
        p.extend_from_slice(&v.to_le_bytes());
    }
    p.extend_from_slice(data);
    s.write_all(&p).await.map_err(|e| e.to_string())
}

/// The next packet of type `id`, skipping the server's own announcements.
async fn receive(s: &mut TcpStream, id: u32) -> Result<Vec<u8>, String> {
    let read = async {
        loop {
            let mut head = [0u8; 16];
            s.read_exact(&mut head).await.map_err(|e| e.to_string())?;
            let size = u32::from_le_bytes([head[12], head[13], head[14], head[15]]) as usize;
            if &head[..4] != b"ORGB" || size > 1 << 20 {
                return Err("that isn't an OpenRGB server".to_string());
            }
            let mut data = vec![0; size];
            s.read_exact(&mut data).await.map_err(|e| e.to_string())?;
            if head[8..12] == id.to_le_bytes() {
                return Ok(data);
            }
        }
    };
    tokio::time::timeout(TIMEOUT, read).await.map_err(|_| "OpenRGB didn't answer".to_string())?
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, tail) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = tail;
        Some(head)
    }
    fn u16(&mut self) -> Option<usize> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
    }
    /// A length-prefixed string.
    fn skip_str(&mut self) -> Option<()> {
        let n = self.u16()?;
        self.take(n).map(|_| ())
    }
}

/// What a controller looked like before Tarn touched it.
struct Controller {
    mode: Option<(u32, Vec<u8>)>,
    colors: Vec<u8>,
}

/// Walk a protocol 0 controller block down to its active mode and colors.
fn parse(data: &[u8]) -> Option<Controller> {
    let mut r = Reader(data);
    r.take(8)?; // size, type
    for _ in 0..5 {
        r.skip_str()?; // name, description, version, serial, location
    }
    let modes = r.u16()?;
    let active = u32::from_le_bytes(r.take(4)?.try_into().ok()?);
    let mut mode = None;
    for i in 0..modes {
        let start = r.0;
        r.skip_str()?;
        r.take(36)?;
        let colors = r.u16()?;
        r.take(colors * 4)?;
        if i as u32 == active {
            mode = Some((active, start[..start.len() - r.0.len()].to_vec()));
        }
    }
    for _ in 0..r.u16()? {
        r.skip_str()?;
        r.take(16)?;
        let matrix = r.u16()?;
        r.take(matrix)?;
    }
    for _ in 0..r.u16()? {
        r.skip_str()?;
        r.take(4)?;
    }
    let n = r.u16()?;
    Some(Controller { mode, colors: r.take(n * 4)?.to_vec() })
}

/// `UPDATE_LEDS` payload for colors already in wire form (r, g, b, 0).
fn leds(colors: &[u8]) -> Vec<u8> {
    let mut p = (6 + colors.len() as u32).to_le_bytes().to_vec();
    p.extend_from_slice(&((colors.len() / 4) as u16).to_le_bytes());
    p.extend_from_slice(colors);
    p
}

async fn restore(s: &mut TcpStream, controllers: &[Controller]) -> Result<(), String> {
    for (i, c) in controllers.iter().enumerate() {
        send(s, i as u32, UPDATE_LEDS, &leds(&c.colors)).await?;
        if let Some((index, block)) = &c.mode {
            let mut p = (8 + block.len() as u32).to_le_bytes().to_vec();
            p.extend_from_slice(&index.to_le_bytes());
            p.extend_from_slice(block);
            send(s, i as u32, UPDATE_MODE, &p).await?;
        }
    }
    Ok(())
}

pub(super) async fn openrgb(addr: &str, player: Player, report: Report, mut stop: watch::Receiver<bool>) -> Result<(), String> {
    let mut s = tokio::time::timeout(TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| "OpenRGB didn't answer".to_string())?
        .map_err(|e| e.to_string())?;
    send(&mut s, 0, NAME, b"Tarn\0").await?;
    send(&mut s, 0, COUNT, &[]).await?;
    let count = receive(&mut s, COUNT).await?;
    let count = count.get(..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or("bad answer")?.min(32);
    let mut controllers = vec![];
    for i in 0..count {
        send(&mut s, i, DATA, &[]).await?;
        let data = receive(&mut s, DATA).await?;
        controllers.push(parse(&data).ok_or("couldn't read a device from OpenRGB")?);
    }
    report.set(Note::Working(format!("{count} device{}", if count == 1 { "" } else { "s" })));

    let _tap = crate::viz::listen();
    let mut bass = crate::haptics::bass_follower(player);
    let started = Instant::now();
    let mut heard: Option<Instant> = None;
    let mut tick = tokio::time::interval(FRAME);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = stopped(&mut stop) => {
                if heard.is_some() {
                    restore(&mut s, &controllers).await?;
                }
                return Ok(());
            }
            _ = tick.tick() => match bass() {
                Some(level) => {
                    if heard.is_none() {
                        for i in 0..count {
                            send(&mut s, i, CUSTOM_MODE, &[]).await?;
                        }
                    }
                    heard = Some(Instant::now());
                    let [r, g, b] = color(started.elapsed().as_secs_f32(), level);
                    for (i, c) in controllers.iter().enumerate() {
                        let all = [r, g, b, 0].repeat(c.colors.len() / 4);
                        send(&mut s, i as u32, UPDATE_LEDS, &leds(&all)).await?;
                    }
                }
                None if heard.is_some_and(|h| h.elapsed() > IDLE) => {
                    restore(&mut s, &controllers).await?;
                    heard = None;
                }
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u16 + 1).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }

    /// Built from the SDK document, not captured from a real server.
    fn controller() -> (Vec<u8>, Vec<u8>) {
        let mut d = vec![0; 8];
        for s in ["Keyboard", "desc", "1", "sn", "usb"] {
            string(&mut d, s);
        }
        d.extend_from_slice(&1u16.to_le_bytes()); // modes
        d.extend_from_slice(&0i32.to_le_bytes()); // active
        let start = d.len();
        string(&mut d, "Rainbow");
        d.extend_from_slice(&[7; 36]);
        d.extend_from_slice(&0u16.to_le_bytes());
        let mode = d[start..].to_vec();
        d.extend_from_slice(&1u16.to_le_bytes()); // zones
        string(&mut d, "Keys");
        d.extend_from_slice(&[0; 16]);
        d.extend_from_slice(&12u16.to_le_bytes()); // 1x1 matrix map
        d.extend_from_slice(&[0; 12]);
        d.extend_from_slice(&1u16.to_le_bytes()); // leds
        string(&mut d, "A");
        d.extend_from_slice(&[0; 4]);
        d.extend_from_slice(&1u16.to_le_bytes()); // colors
        d.extend_from_slice(&[1, 2, 3, 0]);
        (d, mode)
    }

    #[test]
    fn reads_the_active_mode_and_colors() {
        let (data, mode) = controller();
        let c = parse(&data).unwrap();
        assert_eq!(c.mode, Some((0, mode)));
        assert_eq!(c.colors, [1, 2, 3, 0]);
        assert!(parse(&data[..data.len() - 1]).is_none());
    }

    #[test]
    fn wled_splits_long_strips() {
        let packets: Vec<_> = dnrgb(500, [9, 8, 7]).collect();
        assert_eq!(packets.len(), 2);
        assert_eq!(packets[0].len(), 4 + 489 * 3);
        assert_eq!(&packets[1][..7], &[4, 2, 1, 233, 9, 8, 7]);
    }

    #[test]
    fn brightness_follows_the_bass() {
        assert_eq!(color(0.0, 1.0), [255, 0, 0]);
        assert_eq!(color(0.0, 0.0), [15, 0, 0]);
    }
}
