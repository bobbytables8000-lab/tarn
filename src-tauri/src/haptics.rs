//! Bass haptics through Intiface Central (the Buttplug protocol, message
//! version 3, over a local WebSocket). Desktop only, and off every time Tarn
//! starts. Nothing but this computer's UI can turn it on: there is no Tauri
//! command, so the phone remote and Listen together can't reach it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message;

use crate::player::Player;

/// Intiface Central's default server address.
const URL: &str = "ws://127.0.0.1:12345";
const TICK: Duration = Duration::from_millis(50);
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Off,
    Connecting,
    /// Connected, with this many vibrating devices.
    Ready(usize),
    Failed(String),
}

#[derive(Default)]
struct Shared {
    status: Mutex<Status>,
    /// Strongest vibration allowed, percent.
    max: AtomicU32,
    stop: Mutex<Option<watch::Sender<bool>>>,
    /// Bumped on start and stop, so an old session can't overwrite a new one.
    run: AtomicU64,
}

#[derive(Clone, Default)]
pub struct Haptics(Arc<Shared>);

impl Haptics {
    pub fn status(&self) -> Status {
        self.0.status.lock().clone()
    }

    pub fn set_max(&self, percent: u32) {
        self.0.max.store(percent.min(100), Ordering::Relaxed);
    }

    pub fn start(&self, player: Player) {
        self.stop();
        let run = self.0.run.fetch_add(1, Ordering::SeqCst) + 1;
        let (tx, rx) = watch::channel(false);
        *self.0.stop.lock() = Some(tx);
        *self.0.status.lock() = Status::Connecting;
        let shared = self.0.clone();
        tauri::async_runtime::spawn(async move {
            let report = |s: Status| {
                if shared.run.load(Ordering::SeqCst) == run {
                    *shared.status.lock() = s;
                }
            };
            let _tap = crate::viz::listen();
            let mut bass = bass_follower(player);
            let level = move || bass().unwrap_or(0.0);
            let end = session(URL, level, &shared.max, &report, rx).await;
            if shared.run.load(Ordering::SeqCst) == run {
                report(end.map_or_else(Status::Failed, |()| Status::Off));
            }
        });
    }

    /// True if a session was running.
    pub fn stop(&self) -> bool {
        let Some(tx) = self.0.stop.lock().take() else { return false };
        self.0.run.fetch_add(1, Ordering::SeqCst);
        *self.0.status.lock() = Status::Off;
        tx.send(true).is_ok()
    }
}

/// Bass level with a fast rise and a short tail. `None` while the music is
/// paused, buffering or muted. Needs a `viz::listen` guard to hear anything.
pub(crate) fn bass_follower(player: Player) -> impl FnMut() -> Option<f32> {
    let mut level = 0f32;
    move || {
        // The mixer keeps writing silence while paused, so ask the player.
        if !player.is_playing() || player.volume() == 0.0 {
            level = 0.0;
            return None;
        }
        level = crate::viz::bass().max(level * 0.7);
        Some(level)
    }
}

struct Device {
    /// `ScalarCmd` indices of the vibration motors.
    motors: Vec<usize>,
    gap: Duration,
    sent: f32,
    at: Instant,
}

fn add_device(devices: &mut HashMap<u64, Device>, d: &Value) {
    let Some(index) = d["DeviceIndex"].as_u64() else { return };
    let motors: Vec<usize> = d["DeviceMessages"]["ScalarCmd"]
        .as_array()
        .map(|a| a.iter().enumerate().filter(|(_, f)| f["ActuatorType"] == "Vibrate").map(|(i, _)| i).collect())
        .unwrap_or_default();
    if !motors.is_empty() {
        let gap = Duration::from_millis(d["DeviceMessageTimingGap"].as_u64().unwrap_or(0));
        devices.insert(index, Device { motors, gap, sent: 0.0, at: Instant::now() - gap });
    }
}

fn apply(text: &str, devices: &mut HashMap<u64, Device>) {
    let Ok(messages) = serde_json::from_str::<Vec<Value>>(text) else { return };
    for (kind, body) in messages.iter().filter_map(Value::as_object).flatten() {
        match kind.as_str() {
            "DeviceList" => {
                devices.clear();
                body["Devices"].as_array().into_iter().flatten().for_each(|d| add_device(devices, d));
            }
            "DeviceAdded" => add_device(devices, body),
            "DeviceRemoved" => {
                if let Some(i) = body["DeviceIndex"].as_u64() {
                    devices.remove(&i);
                }
            }
            "Error" => eprintln!("haptics: {}", body["ErrorMessage"]),
            _ => {}
        }
    }
}

/// Connect and follow `level` until told to stop.
async fn session(
    url: &str,
    mut level: impl FnMut() -> f32,
    max: &AtomicU32,
    report: &impl Fn(Status),
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    let text = |v: Value| Message::text(Value::Array(vec![v]).to_string());
    let (mut ws, _) = tokio::time::timeout(TIMEOUT, tokio_tungstenite::connect_async(url))
        .await
        .map_err(|_| "timed out".to_string())?
        .map_err(|e| e.to_string())?;
    let hello = json!({ "RequestServerInfo": { "Id": 1, "ClientName": "Tarn", "MessageVersion": 3 } });
    ws.send(text(hello)).await.map_err(|e| e.to_string())?;
    let reply = tokio::time::timeout(TIMEOUT, ws.next()).await.map_err(|_| "timed out".to_string())?;
    let reply = match reply {
        Some(Ok(Message::Text(t))) => serde_json::from_str::<Value>(t.as_str()).map_err(|e| e.to_string())?,
        _ => return Err("no answer from the server".into()),
    };
    let info = &reply[0]["ServerInfo"];
    if info.is_null() {
        return Err(reply[0]["Error"]["ErrorMessage"].as_str().unwrap_or("unexpected answer").to_string());
    }
    // 0 means the server doesn't want pings.
    let ping_every = info["MaxPingTime"].as_u64().filter(|ms| *ms > 0).map(|ms| Duration::from_millis(ms / 2));
    let mut id = 1u64;
    let mut next_id = move || {
        id += 1;
        id
    };
    for kind in ["RequestDeviceList", "StartScanning"] {
        ws.send(text(json!({ kind: { "Id": next_id() } }))).await.map_err(|e| e.to_string())?;
    }
    report(Status::Ready(0));

    let mut devices = HashMap::new();
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut pinged = Instant::now();
    loop {
        tokio::select! {
            _ = stop.changed() => {
                let _ = ws.send(text(json!({ "StopAllDevices": { "Id": next_id() } }))).await;
                let _ = ws.close(None).await;
                return Ok(());
            }
            message = ws.next() => match message {
                Some(Ok(Message::Text(t))) => {
                    apply(t.as_str(), &mut devices);
                    report(Status::Ready(devices.len()));
                }
                Some(Ok(Message::Close(_))) | None => return Err("the server closed the connection".into()),
                Some(Err(e)) => return Err(e.to_string()),
                _ => {}
            },
            _ = tick.tick() => {
                if ping_every.is_some_and(|p| pinged.elapsed() >= p) {
                    pinged = Instant::now();
                    ws.send(text(json!({ "Ping": { "Id": next_id() } }))).await.map_err(|e| e.to_string())?;
                }
                let cap = max.load(Ordering::Relaxed) as f32 / 100.0;
                // Steps of 5% keep the traffic down.
                let strength = (level().clamp(0.0, 1.0) * cap * 20.0).round() / 20.0;
                for (index, d) in &mut devices {
                    if d.sent == strength || (strength > 0.0 && d.at.elapsed() < d.gap) {
                        continue;
                    }
                    let scalars: Vec<Value> = d.motors.iter().map(|m| json!({ "Index": m, "Scalar": strength, "ActuatorType": "Vibrate" })).collect();
                    let cmd = json!({ "ScalarCmd": { "Id": next_id(), "DeviceIndex": index, "Scalars": scalars } });
                    ws.send(text(cmd)).await.map_err(|e| e.to_string())?;
                    d.sent = strength;
                    d.at = Instant::now();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::WebSocketStream;

    async fn read(ws: &mut WebSocketStream<TcpStream>) -> Value {
        let m = tokio::time::timeout(TIMEOUT, ws.next()).await.expect("message in time").unwrap().unwrap();
        serde_json::from_str::<Value>(m.to_text().unwrap()).unwrap()[0].clone()
    }

    async fn reply(ws: &mut WebSocketStream<TcpStream>, v: Value) {
        ws.send(Message::text(json!([v]).to_string())).await.unwrap();
    }

    /// Against a stand-in server written from the v3 spec, not a real Intiface.
    #[tokio::test]
    async fn follows_the_level_and_stops_the_devices() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let level = Arc::new(AtomicU32::new(100));
        let (tx, rx) = watch::channel(false);
        let l = level.clone();
        let client = tokio::spawn(async move {
            let max = AtomicU32::new(50);
            let level = move || l.load(Ordering::SeqCst) as f32 / 100.0;
            session(&url, level, &max, &|_| {}, rx).await
        });

        let mut ws = tokio_tungstenite::accept_async(listener.accept().await.unwrap().0).await.unwrap();
        assert_eq!(read(&mut ws).await["RequestServerInfo"]["MessageVersion"], 3);
        reply(&mut ws, json!({ "ServerInfo": { "Id": 1, "ServerName": "fake", "MessageVersion": 3, "MaxPingTime": 0 } })).await;
        assert!(read(&mut ws).await["RequestDeviceList"].is_object());
        assert!(read(&mut ws).await["StartScanning"].is_object());
        let features = json!([{ "ActuatorType": "Rotate" }, { "ActuatorType": "Vibrate" }]);
        reply(&mut ws, json!({ "DeviceList": { "Id": 2, "Devices": [{ "DeviceIndex": 4, "DeviceMessages": { "ScalarCmd": features } }] } })).await;

        let cmd = read(&mut ws).await["ScalarCmd"].clone();
        assert_eq!(cmd["DeviceIndex"], 4);
        assert_eq!(cmd["Scalars"], json!([{ "Index": 1, "Scalar": 0.5, "ActuatorType": "Vibrate" }]));
        level.store(0, Ordering::SeqCst);
        assert_eq!(read(&mut ws).await["ScalarCmd"]["Scalars"][0]["Scalar"], 0.0);
        tx.send(true).unwrap();
        assert!(read(&mut ws).await["StopAllDevices"].is_object());
        assert_eq!(client.await.unwrap(), Ok(()));
    }
}
