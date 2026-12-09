//! Local regression harness using the same recovery modules as the updater.
pub mod legacy_safety;
pub mod safe_archive;
#[cfg(all(test, windows))]
mod diskfull_acceptance;
#[cfg(all(test, windows))]
mod windows_recovery_acceptance;
pub mod legacy_transaction;
#[path = "../../../shared/update_health.rs"]
pub mod update_health;

#[cfg(test)]
mod health_recovery_tests {
    #[test]
    fn healthy_commit_persists_receipt_and_next_update_keeps_backup() {
        let d = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let target = d.path().join("FeilingClient"); std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("FeilingClient.exe"), b"old").unwrap();
        let tx = crate::legacy_transaction::Transaction::begin(&target).unwrap();
        std::fs::write(target.join("FeilingClient.exe"), b"new").unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", "update_health::tests::worker"])
            .env("HEALTH_TEST_MODE", "healthy").stdout(std::process::Stdio::null());
        crate::update_health::launch_and_commit(&mut command, "test", std::time::Duration::from_secs(5), std::time::Duration::from_millis(30), |pid| tx.commit_healthy(pid, "test")).unwrap();
        let root = target.with_extension("legacy-recovery");
        let receipt: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("health-verified.json")).unwrap()).unwrap();
        assert_eq!(receipt["version"], "test"); assert_eq!(receipt["probes"], 2);
        assert!(receipt.get("token").is_none());
        drop(tx);
        crate::legacy_transaction::Transaction::recover(&target).unwrap();
        assert_eq!(std::fs::read(target.join("FeilingClient.exe")).unwrap(), b"new");
        drop(crate::legacy_transaction::Transaction::begin(&target).unwrap());
        assert!(target.with_extension("legacy-history").is_dir());
    }
    #[test]
    #[ignore = "Disposable updater subprocess only"]
    fn updater_worker() {
        let root = std::path::PathBuf::from(std::env::var_os("HEALTH_RECOVERY_ROOT").unwrap());
        assert!(root.starts_with(std::fs::canonicalize(std::env::temp_dir()).unwrap()));
        let target = root.join("FeilingClient");
        let tx = crate::legacy_transaction::Transaction::begin(&target).unwrap();
        std::fs::write(target.join("FeilingClient.exe"), b"new").unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", "update_health::tests::worker"])
            .env("HEALTH_TEST_MODE", "healthy").stdout(std::process::Stdio::null());
        let _ = crate::update_health::launch_and_commit(&mut command, "test", std::time::Duration::from_secs(10), std::time::Duration::from_millis(30), |pid| {
            std::fs::write(root.join("ready"), pid.to_string()).unwrap();
            // Simulated interruption immediately before durable commit.
            loop { std::thread::sleep(std::time::Duration::from_millis(20)); }
            #[allow(unreachable_code)] tx.commit_healthy(pid, "test")
        });
    }
    #[test]
    fn killed_updater_during_handshake_leaves_recoverable_transaction() {
        let d = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let target = d.path().join("FeilingClient"); std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("FeilingClient.exe"), b"old").unwrap();
        let mut updater = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "health_recovery_tests::updater_worker"])
            .env("HEALTH_RECOVERY_ROOT", d.path()).stdout(std::process::Stdio::null()).spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !d.path().join("ready").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let ready = d.path().join("ready").exists();
        let _ = updater.kill(); updater.wait().unwrap();
        assert!(ready);
        crate::legacy_transaction::Transaction::recover(&target).unwrap();
        assert_eq!(std::fs::read(target.join("FeilingClient.exe")).unwrap(), b"old");
        assert!(!target.with_extension("legacy-recovery").join("committed").exists());
    }
    #[test]
    fn unresponsive_new_process_restores_old_files_and_preserves_identity() {
        let d = tempfile::tempdir_in(std::fs::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let target = d.path().join("FeilingClient");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("FeilingClient.exe"), b"old").unwrap();
        std::fs::write(d.path().join("session"), b"identity").unwrap();
        std::fs::write(d.path().join("uuid"), b"same-device").unwrap();
        let tx = crate::legacy_transaction::Transaction::begin(&target).unwrap();
        std::fs::write(target.join("FeilingClient.exe"), b"new").unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--ignored", "--exact", "update_health::tests::worker"])
            .env("HEALTH_TEST_MODE", "silent").stdout(std::process::Stdio::null());
        let failure = crate::update_health::launch_and_commit(&mut command, "test", std::time::Duration::from_millis(400), std::time::Duration::from_millis(30), |pid| tx.commit_healthy(pid, "test")).unwrap_err();
        assert!(failure.candidate_stopped);
        tx.record_health_failure("test", &failure.to_string()).unwrap();
        tx.restore_pending().unwrap();
        assert_eq!(std::fs::read(target.join("FeilingClient.exe")).unwrap(), b"old");
        assert_eq!(std::fs::read(d.path().join("session")).unwrap(), b"identity");
        assert_eq!(std::fs::read(d.path().join("uuid")).unwrap(), b"same-device");
        assert!(!target.with_extension("legacy-recovery").join("committed").exists());
        assert!(target.with_extension("legacy-recovery").join("health-failed.json").exists());
    }
}
