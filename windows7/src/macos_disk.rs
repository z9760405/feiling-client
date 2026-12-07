use serde_json::Value;
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Collector {
    deadline: Instant,
    cache: HashMap<String, Option<Value>>,
}

impl Collector {
    pub fn new() -> Self {
        Self {
            deadline: Instant::now() + Duration::from_secs(12),
            cache: HashMap::new(),
        }
    }

    fn info(&mut self, target: &str) -> Option<Value> {
        if let Some(value) = self.cache.get(target) {
            return value.clone();
        }
        let value = self.read_info(target);
        self.cache.insert(target.to_owned(), value.clone());
        value
    }

    fn read_info(&self, target: &str) -> Option<Value> {
        let output = tempfile::NamedTempFile::new().ok()?;
        let mut command = Command::new("/usr/sbin/diskutil");
        command.args(["info", "-plist", target]);
        command.stdout(Stdio::from(output.reopen().ok()?));
        if !run_bounded(command, self.deadline) {
            return None;
        }
        // Use Apple's structured plist converter; regular files avoid pipe-buffer deadlocks.
        let mut convert = Command::new("/usr/bin/plutil");
        convert.args(["-convert", "json"]).arg(output.path());
        if !run_bounded(convert, self.deadline) {
            return None;
        }
        let bytes = std::fs::read(output.path()).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn details(&mut self, mount: &str) -> (String, String, String, Option<u16>) {
        let Some(volume) = self.info(mount) else {
            return ("未知".into(), "Unknown".into(), "Unknown".into(), None);
        };
        let mut physical = None;
        if let Some(target) = physical_target(&volume) {
            physical = self.info(&target);
            if let Some(parent) = physical.as_ref().and_then(|v| text(v, "ParentWholeDisk")) {
                let parent = parent.to_owned();
                physical = self.info(&parent).or(physical);
            }
        }
        let health = smart_status(&volume);
        let hardware = physical.as_ref().unwrap_or(&volume);
        let kind = if text(hardware, "BusProtocol") == Some("USB") {
            "USB"
        } else {
            match hardware.get("SolidState").and_then(Value::as_bool) {
                Some(true) => "SSD",
                Some(false) => "HDD",
                None => "Unknown",
            }
        };
        let model = text(hardware, "MediaName").unwrap_or("Unknown");
        (health.into(), kind.into(), model.into(), None)
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|s| !s.trim().is_empty())
}

fn physical_target(volume: &Value) -> Option<String> {
    if let Some(stores) = volume.get("APFSPhysicalStores") {
        let stores = stores.as_array()?;
        // Fusion/multiple stores must not silently select one physical disk.
        return (stores.len() == 1)
            .then(|| text(&stores[0], "APFSPhysicalStore"))
            .flatten()
            .map(str::to_owned);
    }
    if volume.get("APFSContainerReference").is_some() {
        return None;
    }
    text(volume, "ParentWholeDisk")
        .or_else(|| text(volume, "DeviceIdentifier"))
        .map(str::to_owned)
}

fn smart_status(volume: &Value) -> &'static str {
    match text(volume, "SMARTStatus") {
        Some("Verified") => "正常",
        Some("Failing") => "故障",
        Some("Not Supported") => "不支援",
        _ => "未知",
    }
}

fn run_bounded(mut command: Command, deadline: Instant) -> bool {
    if Instant::now() >= deadline {
        return false;
    }
    let deadline = deadline.min(Instant::now() + Duration::from_secs(3));
    command.stdin(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn maps_apfs_snapshot_to_actual_store_without_guessing_disk_zero() {
        let volume = json!({"DeviceIdentifier":"disk17s1s1", "ParentWholeDisk":"disk17",
            "APFSPhysicalStores":[{"APFSPhysicalStore":"disk12s2"}], "SMARTStatus":"Not Supported"});
        assert_eq!(physical_target(&volume).as_deref(), Some("disk12s2"));
        assert_eq!(smart_status(&volume), "不支援");
        assert_eq!(
            physical_target(&json!({"APFSContainerReference":"disk17"})),
            None
        );
        assert_eq!(
            physical_target(&json!({"APFSPhysicalStores":[{}, {}]})),
            None
        );
        assert_eq!(physical_target(&json!({})), None);
    }

    #[test]
    fn missing_and_unrecognized_health_are_not_healthy() {
        for status in ["", "Unknown", "Unavailable", "other"] {
            assert_eq!(smart_status(&json!({"SMARTStatus":status})), "未知");
        }
        assert_eq!(smart_status(&json!({})), "未知");
        assert_eq!(smart_status(&json!({"SMARTStatus":"Failing"})), "故障");
        assert_eq!(smart_status(&json!({"SMARTStatus":"Verified"})), "正常");
    }

    #[test]
    fn hung_command_is_killed_and_reaped() {
        let mut command = Command::new("/bin/sleep");
        command.arg("10");
        let started = Instant::now();
        assert!(!run_bounded(command, started + Duration::from_millis(100)));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    #[ignore = "reads local macOS disks"]
    fn local_disk_probe() {
        let started = Instant::now();
        let mut collector = Collector::new();
        for mount in ["/", "/System/Volumes/Data"] {
            println!("{mount}: {:?}", collector.details(mount));
        }
        println!("elapsed_ms={}", started.elapsed().as_millis());
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    #[ignore = "reads local macOS disk inventory"]
    fn local_dashboard_disk_probe() {
        let started = Instant::now();
        let disks = crate::system_info::SystemInfo::get_dashboard_disks_cached();
        println!(
            "dashboard elapsed_ms={}: {disks:?}",
            started.elapsed().as_millis()
        );
        assert!(!disks.is_empty());
        assert!(started.elapsed() < Duration::from_secs(20));
    }
}
