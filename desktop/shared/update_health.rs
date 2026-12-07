//! Local update handshake. No profile writes and no dependency on EIS connectivity.
use std::{io::{Read, Write}, net::{TcpListener, TcpStream, SocketAddr}, process::{Child, Command}, time::{Duration, Instant}};
type Result<T> = std::result::Result<T, String>;
const ADDRESS: &str = "FEILING_MACOS_HEALTH_ADDRESS";
const TOKEN: &str = "FEILING_MACOS_HEALTH_TOKEN";
const LIMIT: usize = 4096;

fn nonce() -> Result<String> {
    let mut bytes = [0u8; 32];
    #[cfg(windows)] {
        #[link(name = "bcrypt")]
        extern "system" { fn BCryptGenRandom(handle: *mut std::ffi::c_void, buffer: *mut u8, size: u32, flags: u32) -> i32; }
        if unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), 32, 2) } < 0 {
            return Err("Health challenge random generation failed".into());
        }
    }
    #[cfg(unix)] std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).map_err(|e| e.to_string())?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn write_frame(stream: &mut TcpStream, value: &serde_json::Value) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() > LIMIT { return Err("Health frame too large".into()); }
    stream.write_all(&(bytes.len() as u32).to_be_bytes()).and_then(|_| stream.write_all(&bytes)).map_err(|e| e.to_string())
}
fn read_frame(stream: &mut TcpStream, deadline: Instant) -> Result<serde_json::Value> {
    fn bounded_read(stream: &mut TcpStream, mut bytes: &mut [u8], deadline: Instant) -> Result<()> {
        while !bytes.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() { return Err("Health frame deadline exceeded".into()); }
            stream.set_read_timeout(Some(left)).map_err(|e| e.to_string())?;
            let n = stream.read(bytes).map_err(|e| e.to_string())?;
            if n == 0 { return Err("Health channel closed".into()); }
            bytes = &mut bytes[n..];
        }
        Ok(())
    }
    let mut size = [0u8; 4];
    bounded_read(stream, &mut size, deadline)?;
    let size = u32::from_be_bytes(size) as usize;
    if size == 0 || size > LIMIT { return Err("Invalid health frame size".into()); }
    let mut bytes = vec![0; size];
    bounded_read(stream, &mut bytes, deadline)?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

struct Candidate { child: Child, accepted: bool }
impl Candidate {
    fn stop(&mut self) -> Result<()> {
        if self.child.try_wait().map_err(|e| e.to_string())?.is_none() {
            self.child.kill().map_err(|e| e.to_string())?;
            self.child.wait().map_err(|e| e.to_string())?;
        }
        self.accepted = true;
        Ok(())
    }
}
impl Drop for Candidate {
    fn drop(&mut self) {
        if !self.accepted {
            // Only our child handle, never kill by a product/process name.
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[derive(Debug)]
pub struct Failure { pub message: String, pub candidate_stopped: bool }
impl From<String> for Failure {
    fn from(message: String) -> Self { Self { message, candidate_stopped: true } }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.message.fmt(f) }
}

/// Holds the updater transaction lock through both UI probes and durable commit.
pub fn launch_and_commit(command: &mut Command, version: &str, timeout: Duration,
    settle: Duration, commit: impl FnOnce(u32) -> Result<()>) -> std::result::Result<(), Failure> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let token = nonce()?;
    command.env(ADDRESS, listener.local_addr().map_err(|e| e.to_string())?.to_string()).env(TOKEN, &token);
    let mut candidate = Candidate { child: command.spawn().map_err(|e| e.to_string())?, accepted: false };
    let deadline = Instant::now() + timeout;
    let mut first = None;
    let mut round = 1u64;
    let result = (|| -> Result<()> { loop {
        if candidate.child.try_wait().map_err(|e| e.to_string())?.is_some() { return Err("Candidate exited before healthy commit".into()); }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() { return Err("Candidate UI health timed out; update remains uncommitted".into()); }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let bound = remaining.min(Duration::from_secs(2));
                stream.set_read_timeout(Some(bound)).map_err(|e| e.to_string())?;
                stream.set_write_timeout(Some(bound)).map_err(|e| e.to_string())?;
                let Ok(message) = read_frame(&mut stream, Instant::now() + bound) else { continue; };
                if message["token"] != token || message["pid"].as_u64() != Some(candidate.child.id() as u64)
                    || message["version"] != version || message["round"].as_u64() != Some(round) { continue; }
                if Instant::now() >= deadline { return Err("Candidate health deadline expired".into()); }
                if round == 1 {
                    first = Some(Instant::now()); round = 2;
                    write_frame(&mut stream, &serde_json::json!({"state":"probe-again","delay_ms":settle.as_millis() as u64}))?;
                } else {
                    if first.unwrap().elapsed() < settle { return Err("Candidate skipped stability interval".into()); }
                    if candidate.child.try_wait().map_err(|e| e.to_string())?.is_some() { return Err("Candidate exited during health probe".into()); }
                    commit(candidate.child.id())?;
                    candidate.accepted = true;
                    // Durable journal is authoritative if the final socket reply is lost.
                    if let Err(e) = write_frame(&mut stream, &serde_json::json!({"state":"committed"})) {
                        eprintln!("Update committed, final health reply lost: {e}");
                    }
                    return Ok(());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(e.to_string()),
        }
    } })();
    if let Err(message) = result {
        return match candidate.stop() {
            Ok(()) => Err(Failure { message, candidate_stopped: true }),
            Err(stop) => Err(Failure { message: format!("{message}; cannot confirm candidate stopped: {stop}"), candidate_stopped: false }),
        };
    }
    Ok(())
}

pub struct ClientProbe { address: SocketAddr, token: String }
impl ClientProbe {
    pub fn from_env() -> Result<Option<Self>> {
        match (std::env::var(ADDRESS).ok(), std::env::var(TOKEN).ok()) {
            (None, None) => Ok(None),
            (Some(address), Some(token)) => {
                let address: SocketAddr = address.parse().map_err(|_| "Invalid health address")?;
                if address.ip() != std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) || address.port() == 0
                    || token.len() != 64 || !token.bytes().all(|c| c.is_ascii_hexdigit()) { return Err("Invalid local health challenge".into()); }
                Ok(Some(Self { address, token }))
            }
            _ => Err("Incomplete health challenge".into()),
        }
    }
    /// Called only after a successful UI event-loop probe, once for each round.
    pub fn exchange(&self, version: &str, round: u64) -> Result<Duration> {
        let mut stream = TcpStream::connect_timeout(&self.address, Duration::from_secs(3)).map_err(|e| e.to_string())?;
        stream.set_read_timeout(Some(Duration::from_secs(120))).map_err(|e| e.to_string())?;
        stream.set_write_timeout(Some(Duration::from_secs(3))).map_err(|e| e.to_string())?;
        write_frame(&mut stream, &serde_json::json!({"token":self.token,"pid":std::process::id(),"version":version,"round":round}))?;
        let reply = read_frame(&mut stream, Instant::now() + Duration::from_secs(120))?;
        if round == 1 && reply["state"] == "probe-again" {
            let ms = reply["delay_ms"].as_u64().filter(|n| *n <= 10000).ok_or("Invalid health interval")?;
            Ok(Duration::from_millis(ms))
        } else if round == 2 && reply["state"] == "committed" { Ok(Duration::ZERO) }
        else { Err("Updater did not confirm health/commit".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Child process only"]
    fn worker() {
        let mode = std::env::var("HEALTH_TEST_MODE").unwrap();
        if mode == "exit" { return; }
        if mode == "silent" { std::thread::sleep(Duration::from_secs(30)); return; }
        let probe = ClientProbe::from_env().unwrap().unwrap();
        if matches!(mode.as_str(), "wrong-token" | "wrong-pid" | "wrong-round" | "oversize" | "partial-frame") {
            let mut stream = TcpStream::connect(probe.address).unwrap();
            if mode == "oversize" { stream.write_all(&((LIMIT + 1) as u32).to_be_bytes()).unwrap(); }
            else if mode == "partial-frame" { stream.write_all(&[0]).unwrap(); }
            else {
                write_frame(&mut stream, &serde_json::json!({
                    "token": if mode == "wrong-token" { "0".repeat(64) } else { probe.token.clone() },
                    "pid": if mode == "wrong-pid" { 0 } else { std::process::id() },
                    "version":"test", "round": if mode == "wrong-round" { 2 } else { 1 }
                })).unwrap();
            }
            std::thread::sleep(Duration::from_secs(30)); return;
        }
        let version = if mode == "wrong-version" { "old" } else { "test" };
        let delay = probe.exchange(version, 1).unwrap();
        std::thread::sleep(delay);
        if mode == "first-only" { return; }
        let _ = probe.exchange(version, 2);
    }
    fn command(mode: &str) -> Command {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--ignored", "--exact", "update_health::tests::worker"])
            .env("HEALTH_TEST_MODE", mode).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()); c
    }
    #[test]
    fn failed_candidates_never_commit_and_can_restore() {
        for mode in ["exit", "silent", "wrong-version", "first-only", "wrong-token", "wrong-pid", "wrong-round", "oversize", "partial-frame"] {
            let mut committed = false;
            let result = launch_and_commit(&mut command(mode), "test", Duration::from_millis(400), Duration::from_millis(30), |_| { committed = true; Ok(()) });
            assert!(result.unwrap_err().candidate_stopped, "{mode}");
            assert!(!committed);
        }
    }
    #[test]
    fn two_probes_commit_once_without_any_remote_server() {
        let mut count = 0;
        launch_and_commit(&mut command("healthy"), "test", Duration::from_secs(5), Duration::from_millis(30), |_| { count += 1; Ok(()) }).unwrap();
        assert_eq!(count, 1);
    }
    #[test]
    fn commit_failure_is_not_success() {
        assert!(launch_and_commit(&mut command("healthy"), "test", Duration::from_secs(5), Duration::from_millis(30), |_| Err("disk full".into())).is_err());
    }
    #[test]
    fn challenges_are_unique() { assert_ne!(nonce().unwrap(), nonce().unwrap()); }
}

