//! Per-device negotiated links, independent of address-level Internet tests.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Interface {
    pub name: String,
    pub mac: String,
    pub ip: String,
    pub link: Link,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    pub kind: String,
    pub status: String,
    pub receive_mbps: Option<f64>,
    pub transmit_mbps: Option<f64>,
    pub observed_at: chrono::DateTime<chrono::Utc>,
    pub source: String,
}

fn link(kind: &str, status: &str, rx: Option<f64>, tx: Option<f64>, source: &str) -> Link {
    let valid = |n: Option<f64>| {
        n.filter(|n| status == "connected" && n.is_finite() && *n > 0.0 && *n <= 1_000_000.0)
    };
    Link {
        kind: kind.into(),
        status: status.into(),
        receive_mbps: valid(rx),
        transmit_mbps: valid(tx),
        observed_at: chrono::Utc::now(),
        source: source.into(),
    }
}

// A file avoids pipe-buffer deadlocks. Timeouts kill/reap the probe; no shell or elevation.
fn probe(program: &str, args: &[&str], seconds: u64) -> Option<String> {
    let mut file = tempfile::tempfile().ok()?;
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::from(file.try_clone().ok()?));
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    if file.metadata().ok()?.len() > 1_048_576 {
        return None;
    }
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut result = String::new();
    file.read_to_string(&mut result).ok()?;
    Some(result)
}

#[cfg(any(target_os = "windows", test))]
fn windows_rows(text: &str) -> Vec<Interface> {
    let Ok(value) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return vec![];
    };
    let rows = match value {
        Value::Array(rows) => rows,
        Value::Object(_) => vec![value],
        _ => vec![],
    };
    rows.iter()
        .filter_map(|v| {
            let name = v["Name"].as_str()?.to_owned();
            let status = match v["MediaConnectState"].as_u64() {
                Some(1) => "connected",
                Some(2) => "disconnected",
                _ => "unknown",
            };
            let kind = if v["Virtual"] == true || v["HardwareInterface"] == false {
                "virtual"
            } else {
                match v["InterfaceType"].as_u64() {
                    Some(71) => "wifi",
                    Some(6) => "ethernet",
                    _ => "unknown",
                }
            };
            Some(Interface {
                name,
                mac: v["MacAddress"].as_str().unwrap_or("").into(),
                ip: String::new(),
                link: link(
                    kind,
                    status,
                    v["ReceiveLinkSpeed"].as_f64().map(|n| n / 1_000_000.0),
                    v["TransmitLinkSpeed"].as_f64().map(|n| n / 1_000_000.0),
                    "windows_netadapter",
                ),
            })
        })
        .collect()
}

#[cfg(any(target_os = "macos", test))]
fn mac_rows(text: &str, ports: &str, wifi: &Value) -> Vec<Interface> {
    let mut port_names = std::collections::HashMap::new();
    let mut port = "";
    for line in ports.lines() {
        if let Some(v) = line.strip_prefix("Hardware Port: ") {
            port = v;
        }
        if let Some(v) = line.strip_prefix("Device: ") {
            port_names.insert(v, port);
        }
    }
    let mut blocks: Vec<(&str, String)> = vec![];
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            if let Some((name, _)) = line.split_once(": flags=") {
                blocks.push((name, String::new()));
            }
        } else if let Some((_, body)) = blocks.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    blocks
        .into_iter()
        .filter(|(name, _)| *name != "lo0")
        .map(|(name, body)| {
            let field = |prefix: &str| body.lines().find_map(|l| l.trim().strip_prefix(prefix));
            let label = port_names.get(name).copied().unwrap_or(name);
            let virtual_interface = [
                "utun", "ppp", "bridge", "vmenet", "awdl", "llw", "gif", "stf", "ap",
            ]
            .iter()
            .any(|p| name.starts_with(p));
            let kind = if virtual_interface {
                "virtual"
            } else if label == "Wi-Fi" || label == "AirPort" {
                "wifi"
            } else if port_names.contains_key(name) && !label.starts_with("Thunderbolt") {
                "ethernet"
            } else {
                "unknown"
            };
            let status = match field("status: ") {
                Some("active") => "connected",
                Some("inactive") => "disconnected",
                _ => "unknown",
            };
            // Read only the negotiated medium, never the advertised hardware-port name.
            let speed = field("media: ").and_then(|media| {
                media
                    .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
                    .find_map(|token| {
                        token
                            .split_once("Base-")
                            .and_then(|(n, _)| n.parse::<f64>().ok())
                    })
            });
            let mut info = link(kind, status, speed, speed, "macos_ifconfig");
            if kind == "wifi" {
                info.receive_mbps = None;
                info.transmit_mbps = None;
                if let Some(rows) = wifi.as_array() {
                    for row in rows {
                        if row["name"] == name {
                            info = link(
                                kind,
                                status,
                                None,
                                row["transmit_mbps"].as_f64(),
                                "macos_corewlan",
                            );
                        }
                    }
                }
            }
            Interface {
                name: if name == label {
                    name.into()
                } else {
                    format!("{label} ({name})")
                },
                mac: field("ether ").unwrap_or("").into(),
                ip: field("inet ")
                    .and_then(|s| s.split_whitespace().next())
                    .unwrap_or("")
                    .into(),
                link: info,
            }
        })
        .collect()
}

pub fn collect() -> Vec<Interface> {
    #[cfg(all(target_os = "windows", feature = "win7-compat"))]
    {
        let Some((adapters, configs)) = crate::wmi_native::queries::legacy_network_adapters() else {
            return vec![];
        };
        return adapters.into_iter().filter_map(|adapter| {
            let name = adapter.connection_name.filter(|s| !s.is_empty())?;
            let description = adapter.name.unwrap_or_default().to_ascii_lowercase();
            let kind = if adapter.physical_adapter == Some(false)
                || ["virtual", "hyper-v", "vmware", "virtualbox"].iter().any(|s| description.contains(s)) {
                "virtual"
            } else if adapter.adapter_type == Some(9) || description.contains("wireless") || description.contains("wi-fi") {
                "wifi"
            } else if adapter.adapter_type == Some(0) {
                "ethernet"
            } else { "unknown" };
            let status = match adapter.net_connection_status {
                Some(2) => "connected",
                Some(0 | 4 | 7) => "disconnected",
                _ => "unknown",
            };
            let ip = configs.iter().find(|c| c.index == adapter.index)
                .and_then(|c| c.addresses.as_ref())
                .and_then(|addresses| addresses.iter().find(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok()))
                .cloned().unwrap_or_default();
            // WMI reports one interface rate, not independent Wi-Fi RX/TX rates.
            let speed = adapter.speed.map(|n| n as f64 / 1_000_000.0);
            let rates = if kind == "wifi" { None } else { speed };
            Some(Interface { name, mac: adapter.mac.unwrap_or_default(), ip,
                link: link(kind, status, rates, rates, "windows_wmi_legacy") })
        }).collect();
    }
    #[cfg(all(target_os = "windows", not(feature = "win7-compat")))]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
        let program = format!("{root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe");
        let script = "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false); Get-NetAdapter -ErrorAction Stop | Select-Object Name,MacAddress,MediaConnectState,InterfaceType,HardwareInterface,Virtual,ReceiveLinkSpeed,TransmitLinkSpeed | ConvertTo-Json -Compress";
        return probe(
            &program,
            &["-NoProfile", "-NonInteractive", "-Command", script],
            5,
        )
        .map(|s| windows_rows(&s))
        .unwrap_or_default();
    }
    #[cfg(target_os = "macos")]
    {
        let Some(text) = probe("/sbin/ifconfig", &["-a"], 2) else {
            return vec![];
        };
        let ports =
            probe("/usr/sbin/networksetup", &["-listallhardwareports"], 2).unwrap_or_default();
        // CoreWLAN queries current TX directly, without scanning nearby networks.
        let script = "ObjC.import('CoreWLAN'); JSON.stringify((ObjC.unwrap($.CWWiFiClient.sharedWiFiClient.interfaces) || []).map(function(i) { return {name:ObjC.unwrap(i.interfaceName), transmit_mbps:i.transmitRate}; }));";
        let wifi = probe("/usr/bin/osascript", &["-l", "JavaScript", "-e", script], 2)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Value::Null);
        return mac_rows(&text, &ports, &wifi);
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn stalled_probe_is_killed_without_hanging_collection() {
        let started = Instant::now();
        assert!(probe("/bin/sleep", &["5"], 0).is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
    }
    #[test]
    fn windows_numeric_rates_disconnected_and_virtual() {
        let rows = windows_rows(
            r#"[{"Name":"NIC","MediaConnectState":1,"InterfaceType":6,"ReceiveLinkSpeed":2500000000,"TransmitLinkSpeed":1000000000},{"Name":"unplugged","MediaConnectState":2,"ReceiveLinkSpeed":1000000000},{"Name":"VPN","MediaConnectState":1,"Virtual":true,"ReceiveLinkSpeed":0}]"#,
        );
        assert_eq!(rows[0].link.receive_mbps, Some(2500.0));
        assert_eq!(rows[0].link.transmit_mbps, Some(1000.0));
        assert_eq!(rows[1].link.receive_mbps, None);
        assert_eq!(rows[2].link.kind, "virtual");
        assert_eq!(rows[2].link.receive_mbps, None);
        assert!(windows_rows("bad json").is_empty());
    }
    #[test]
    fn mac_uses_negotiated_media_not_product_rating() {
        let rows = mac_rows("en7: flags=1\n\tmedia: autoselect (100Base-TX <full-duplex>)\n\tstatus: active\nen0: flags=1\n\tmedia: autoselect\n\tstatus: inactive\n", "Hardware Port: USB 2.5G LAN\nDevice: en7\nHardware Port: Wi-Fi\nDevice: en0\n", &Value::Null);
        assert_eq!(rows[0].link.transmit_mbps, Some(100.0));
        assert_eq!(rows[1].link.transmit_mbps, None);
        assert_eq!(rows[1].link.kind, "wifi");
    }
    #[test]
    fn mac_wifi_tx_is_not_fabricated_as_rx() {
        let wifi = serde_json::json!([{"name":"en0","transmit_mbps":866.7}]);
        let rows = mac_rows(
            "en0: flags=1\n\tstatus: active\n",
            "Hardware Port: Wi-Fi\nDevice: en0\n",
            &wifi,
        );
        assert_eq!(rows[0].link.transmit_mbps, Some(866.7));
        assert_eq!(rows[0].link.receive_mbps, None);
    }
    #[test]
    fn mac_wifi_zero_and_other_interface_rates_are_not_used() {
        let wifi = serde_json::json!([{"name":"en1","transmit_mbps":866.7},{"name":"en0","transmit_mbps":0}]);
        let rows = mac_rows(
            "en0: flags=1\n\tstatus: active\n",
            "Hardware Port: Wi-Fi\nDevice: en0\n",
            &wifi,
        );
        assert_eq!(rows[0].link.transmit_mbps, None);
        assert_eq!(rows[0].link.receive_mbps, None);
    }
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires an actively connected Wi-Fi interface; no network changes"]
    fn active_wifi_link_probe() {
        let started = Instant::now();
        let rows = collect();
        let wifi = rows
            .iter()
            .find(|r| r.link.kind == "wifi" && r.link.status == "connected")
            .expect("Connect Wi-Fi before this opt-in test");
        assert_eq!(wifi.link.source, "macos_corewlan");
        assert!(wifi.link.transmit_mbps.is_some_and(|n| n > 0.0));
        assert_eq!(wifi.link.receive_mbps, None);
        println!(
            "Wi-Fi TX={:?} Mbps; RX unavailable; elapsed_ms={}",
            wifi.link.transmit_mbps,
            started.elapsed().as_millis()
        );
    }
    #[test]
    #[ignore = "reads local network interfaces; no speed test or network changes"]
    fn local_network_link_probe() {
        let started = Instant::now();
        let rows = collect();
        assert!(!rows.is_empty());
        assert!(started.elapsed() < Duration::from_secs(10));
        for row in rows {
            println!(
                "{}: {} {} RX={:?} TX={:?}",
                row.name,
                row.link.kind,
                row.link.status,
                row.link.receive_mbps,
                row.link.transmit_mbps
            );
        }
    }
}
