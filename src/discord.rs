//! Discord Rich Presence ("Editing my-video.msproj" on the user's Discord
//! profile). Talks to the local Discord app over its IPC socket / named pipe;
//! nothing is sent anywhere if Discord isn't running or the option is off.
//!
//! Protocol: frames of `[opcode u32 LE][length u32 LE][JSON]`. Opcode 0 is the
//! handshake, 1 a command (SET_ACTIVITY), 2 close, 3/4 ping/pong.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Motionsmith's Discord application.
pub const CLIENT_ID: &str = "1584712151015104583";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordPrefs {
    /// Show "Motionsmith" as the current activity on Discord.
    pub enabled: bool,
    /// Also show the project name (off: just "Editing a video").
    pub show_project: bool,
    /// Show the export progress while exporting.
    pub show_export: bool,
}

impl Default for DiscordPrefs {
    fn default() -> Self {
        Self { enabled: true, show_project: false, show_export: true }
    }
}

/// What to show.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Presence {
    /// First line ("Editing a video", "Editing “Holiday”").
    pub details: String,
    /// Second line ("Timeline 03:12", "Exporting 45 %").
    pub state: String,
    /// Unix seconds the session started (Discord shows "elapsed").
    pub start: u64,
}

enum Msg {
    Set(Option<Presence>),
}

/// Owns the background connection thread.
pub struct Discord {
    tx: Sender<Msg>,
    last: Option<Option<Presence>>,
    pub session_start: u64,
}

impl Default for Discord {
    fn default() -> Self {
        Self::new()
    }
}

impl Discord {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        std::thread::Builder::new().name("discord-rpc".into()).spawn(move || worker(rx)).ok();
        let session_start = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        Self { tx, last: None, session_start }
    }

    /// Set (or clear, with `None`) the presence. Cheap: only changes are sent.
    pub fn set(&mut self, p: Option<Presence>) {
        if self.last.as_ref() == Some(&p) {
            return;
        }
        self.last = Some(p.clone());
        let _ = self.tx.send(Msg::Set(p));
    }
}

// ------------------------------------------------------------------ transport

trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

#[cfg(unix)]
fn connect() -> Option<Box<dyn Conn>> {
    use std::os::unix::net::UnixStream;
    let mut bases: Vec<std::path::PathBuf> = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].iter().filter_map(|v| std::env::var_os(v)).map(Into::into).collect();
    bases.push("/tmp".into());
    // Flatpak and Snap builds of Discord put the socket in a sub-folder
    let subs = ["", "app/com.discordapp.Discord", "app/com.discordapp.DiscordCanary", ".flatpak/com.discordapp.Discord/xdg-run", "snap.discord", "snap.discord-canary"];
    for b in &bases {
        for s in subs {
            for i in 0..10 {
                let p = b.join(s).join(format!("discord-ipc-{i}"));
                if let Ok(st) = UnixStream::connect(&p) {
                    let _ = st.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = st.set_write_timeout(Some(Duration::from_secs(5)));
                    return Some(Box::new(st));
                }
            }
        }
    }
    None
}

#[cfg(windows)]
fn connect() -> Option<Box<dyn Conn>> {
    for i in 0..10 {
        let p = format!(r"\\?\pipe\discord-ipc-{i}");
        if let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(&p) {
            return Some(Box::new(f));
        }
    }
    None
}

#[cfg(not(any(unix, windows)))]
fn connect() -> Option<Box<dyn Conn>> {
    None
}

fn send(c: &mut dyn Conn, op: u32, json: &serde_json::Value) -> std::io::Result<()> {
    let body = json.to_string();
    let mut buf = Vec::with_capacity(8 + body.len());
    buf.extend_from_slice(&op.to_le_bytes());
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    buf.extend_from_slice(body.as_bytes());
    c.write_all(&buf)?;
    c.flush()
}

fn recv(c: &mut dyn Conn) -> std::io::Result<(u32, serde_json::Value)> {
    let mut head = [0u8; 8];
    c.read_exact(&mut head)?;
    let op = u32::from_le_bytes(head[0..4].try_into().unwrap());
    let len = u32::from_le_bytes(head[4..8].try_into().unwrap()) as usize;
    if len > 1 << 20 {
        return Err(std::io::Error::other("frame too large"));
    }
    let mut body = vec![0u8; len];
    c.read_exact(&mut body)?;
    Ok((op, serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null)))
}

/// Read the reply to a command, answering pings on the way.
fn reply(c: &mut dyn Conn) -> std::io::Result<serde_json::Value> {
    loop {
        let (op, v) = recv(c)?;
        match op {
            1 => return Ok(v),
            2 => return Err(std::io::Error::other("closed by Discord")),
            3 => send(c, 4, &v)?,
            _ => {}
        }
    }
}

fn handshake() -> Option<Box<dyn Conn>> {
    handshake_on(connect()?)
}

fn handshake_on(mut c: Box<dyn Conn>) -> Option<Box<dyn Conn>> {
    send(&mut *c, 0, &serde_json::json!({ "v": 1, "client_id": CLIENT_ID })).ok()?;
    let r = reply(&mut *c).ok()?;
    (r.get("evt").and_then(|e| e.as_str()) == Some("READY")).then_some(c)
}

fn activity_json(p: &Option<Presence>, nonce: u64) -> serde_json::Value {
    let activity = p.as_ref().map(|p| {
        let mut a = serde_json::json!({
            "details": clip(&p.details),
            "assets": { "large_image": "logo", "large_text": "Motionsmith video editor" },
            "timestamps": { "start": p.start },
        });
        if !p.state.is_empty() {
            a["state"] = clip(&p.state).into();
        }
        a
    });
    serde_json::json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": activity },
        "nonce": nonce.to_string(),
    })
}

/// Discord rejects fields shorter than 2 or longer than 128 characters.
fn clip(s: &str) -> String {
    let mut t: String = s.chars().take(120).collect();
    while t.chars().count() < 2 {
        t.push(' ');
    }
    t
}

fn worker(rx: Receiver<Msg>) {
    let mut conn: Option<Box<dyn Conn>> = None;
    let mut want: Option<Option<Presence>> = None;
    let mut sent: Option<Option<Presence>> = None;
    let mut last_try = Instant::now() - Duration::from_secs(60);
    let mut last_send = Instant::now() - Duration::from_secs(60);
    let mut nonce = 0u64;
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Msg::Set(p)) => want = Some(p),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(Msg::Set(p)) = rx.try_recv() {
            want = Some(p);
        }
        let Some(w) = want.clone() else { continue };
        if sent.as_ref() == Some(&w) {
            continue;
        }
        if conn.is_none() {
            // nothing to clear on a fresh connection
            if w.is_none() {
                sent = Some(None);
                continue;
            }
            if last_try.elapsed() < Duration::from_secs(20) {
                continue;
            }
            last_try = Instant::now();
            conn = handshake();
            sent = None;
            if conn.is_none() {
                continue;
            }
        }
        // Discord allows about 5 updates per 20 s
        if last_send.elapsed() < Duration::from_secs(4) {
            continue;
        }
        let c = conn.as_mut().unwrap();
        nonce += 1;
        let ok = send(&mut **c, 1, &activity_json(&w, nonce)).is_ok() && reply(&mut **c).is_ok();
        last_send = Instant::now();
        if ok {
            sent = Some(w);
        } else {
            conn = None;
        }
    }
    // app closing: clear the activity
    if let Some(c) = conn.as_mut() {
        let _ = send(&mut **c, 1, &activity_json(&None, nonce + 1));
        let _ = send(&mut **c, 2, &serde_json::json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        struct Pipe(Vec<u8>, usize);
        impl Read for Pipe {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                let n = b.len().min(self.0.len() - self.1);
                b[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
                self.1 += n;
                Ok(n)
            }
        }
        impl Write for Pipe {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut p = Pipe(Vec::new(), 0);
        let p0 = Presence { details: "Editing a video".into(), state: "x".into(), start: 5 };
        let j = activity_json(&Some(p0), 3);
        send(&mut p, 1, &j).unwrap();
        assert_eq!(&p.0[0..4], &1u32.to_le_bytes());
        let (op, v) = recv(&mut p).unwrap();
        assert_eq!(op, 1);
        assert_eq!(v["cmd"], "SET_ACTIVITY");
        assert_eq!(v["args"]["activity"]["details"], "Editing a video");
        assert_eq!(v["args"]["activity"]["state"], "x "); // padded to Discord's minimum
        assert_eq!(v["nonce"], "3");
        assert!(activity_json(&None, 1)["args"]["activity"].is_null());
    }

    /// Fake Discord on the other end of a socket pair: handshake, a ping, then SET_ACTIVITY.
    #[cfg(unix)]
    #[test]
    fn talks_to_a_fake_discord() {
        use std::os::unix::net::UnixStream;
        let (a, mut b) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let (op, v) = recv(&mut b).unwrap();
            assert_eq!(op, 0);
            assert_eq!(v["client_id"], CLIENT_ID);
            send(&mut b, 1, &serde_json::json!({"cmd": "DISPATCH", "evt": "READY"})).unwrap();
            let (op, v) = recv(&mut b).unwrap();
            assert_eq!(op, 1);
            send(&mut b, 3, &serde_json::json!({"ping": 1})).unwrap();
            send(&mut b, 1, &serde_json::json!({"cmd": "SET_ACTIVITY", "nonce": v["nonce"]})).unwrap();
            let (op, _) = recv(&mut b).unwrap();
            assert_eq!(op, 4, "ping answered with pong");
            v
        });
        let mut c = handshake_on(Box::new(a)).expect("handshake");
        let p = Presence { details: "Editing “Trip”".into(), state: "Exporting 45 %".into(), start: 1 };
        send(&mut *c, 1, &activity_json(&Some(p), 7)).unwrap();
        assert_eq!(reply(&mut *c).unwrap()["nonce"], "7");
        let v = server.join().unwrap();
        assert_eq!(v["args"]["activity"]["state"], "Exporting 45 %");
        assert_eq!(v["args"]["pid"], std::process::id());
    }

    /// Talks to the real Discord app: `cargo test live_discord -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_discord() {
        let mut c = handshake().expect("Discord is not running");
        let p = Presence { details: "Editing a video".into(), state: "Timeline 1:23".into(), start: 1 };
        send(&mut *c, 1, &activity_json(&Some(p), 1)).unwrap();
        let r = reply(&mut *c).unwrap();
        println!("SET_ACTIVITY reply: {r}");
        assert!(r.get("evt").map(|e| e != "ERROR").unwrap_or(true), "{r}");
        std::thread::sleep(Duration::from_secs(15));
        send(&mut *c, 1, &activity_json(&None, 2)).unwrap();
        println!("clear reply: {}", reply(&mut *c).unwrap());
    }
}
