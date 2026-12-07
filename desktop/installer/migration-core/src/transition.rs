//! Decisions for the one-time desktop-to-service handoff.
//! Evidence is supplied by a privileged verifier, never by a Client request.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Desktop,
    Prepared,
    Installing,
    Verifying,
    Service,
    Recovering,
    DesktopRestored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    PreserveDesktop,
    RunInstaller,
    WaitForInstaller,
    VerifyService,
    RecoverDesktop,
    HoldForRepair,
    Complete,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Evidence {
    pub original_backup_verified: bool,
    pub package_verified: bool,
    pub original_user_matches: bool,
    pub identity_verified: bool,
    pub recovery_armed: bool,
    pub service_healthy: bool,
    pub installer_running: bool,
    pub installer_succeeded: bool,
}

pub fn next(phase: Phase, evidence: Evidence) -> Action {
    if evidence.installer_running {
        return Action::WaitForInstaller;
    }
    match phase {
        Phase::Prepared
            if evidence.original_backup_verified
                && evidence.package_verified
                && evidence.original_user_matches
                && evidence.identity_verified
                && evidence.recovery_armed =>
        {
            Action::RunInstaller
        }
        Phase::Installing if evidence.installer_succeeded => Action::VerifyService,
        Phase::Verifying | Phase::Service
            if evidence.installer_succeeded
                && evidence.service_healthy
                && evidence.identity_verified =>
        {
            Action::Complete
        }
        Phase::Installing | Phase::Verifying | Phase::Recovering | Phase::Service => {
            if evidence.original_backup_verified && evidence.recovery_armed {
                Action::RecoverDesktop
            } else {
                Action::HoldForRepair
            }
        }
        _ => Action::PreserveDesktop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_original_backup_never_starts_installer() {
        assert_eq!(
            next(Phase::Prepared, Evidence::default()),
            Action::PreserveDesktop
        );
    }
    fn verified() -> Evidence {
        Evidence {
            original_backup_verified: true,
            package_verified: true,
            original_user_matches: true,
            identity_verified: true,
            recovery_armed: true,
            ..Evidence::default()
        }
    }
    #[test]
    fn active_installer_blocks_both_new_install_and_recovery() {
        let mut evidence = verified();
        evidence.installer_running = true;
        for phase in [Phase::Prepared, Phase::Installing, Phase::Recovering] {
            assert_eq!(next(phase, evidence), Action::WaitForInstaller);
        }
    }
    #[test]
    fn installer_success_is_not_service_acceptance() {
        let mut evidence = verified();
        evidence.installer_succeeded = true;
        assert_eq!(next(Phase::Installing, evidence), Action::VerifyService);
        assert_ne!(next(Phase::Verifying, evidence), Action::Complete);
        evidence.service_healthy = true;
        assert_eq!(next(Phase::Verifying, evidence), Action::Complete);
        evidence.identity_verified = false;
        assert_eq!(next(Phase::Verifying, evidence), Action::RecoverDesktop);
    }
    #[test]
    fn failures_restore_only_verified_originals_and_do_not_retry_automatically() {
        assert_eq!(next(Phase::Installing, verified()), Action::RecoverDesktop);
        assert_eq!(next(Phase::Recovering, verified()), Action::RecoverDesktop);
        assert_eq!(
            next(Phase::DesktopRestored, verified()),
            Action::PreserveDesktop
        );
        assert_eq!(
            next(Phase::Recovering, Evidence::default()),
            Action::HoldForRepair
        );
    }
    #[test]
    fn each_prerequisite_is_required_before_install() {
        assert_eq!(next(Phase::Prepared, verified()), Action::RunInstaller);
        for missing in 0..5 {
            let mut e = verified();
            match missing {
                0 => e.original_backup_verified = false,
                1 => e.package_verified = false,
                2 => e.original_user_matches = false,
                3 => e.identity_verified = false,
                _ => e.recovery_armed = false,
            }
            assert_eq!(next(Phase::Prepared, e), Action::PreserveDesktop);
        }
    }
    #[test]
    fn existing_desktop_does_not_opt_in_without_preparation() {
        assert_eq!(next(Phase::Desktop, verified()), Action::PreserveDesktop);
    }
}
