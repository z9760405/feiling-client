# Single-MSI migration core

The MSI integrates this library through `../msi-actions`. Synthetic tests of this
library are not a substitute for real desktop-to-service migration acceptance.

This library handles an **existing** session only. It does not pick a Windows
profile, create a fresh UUID, manage services, install packages, or alter updater
paths. It has no credential logging and never accepts session data through MSI
properties. A successful test here is not Client installation acceptance.

## Data contract

- Accept validated legacy JSON, FCS1 CurrentUser DPAPI, or FCS2 DPAPI envelopes.
- Preserve original JSON bytes when changing scope, including unknown fields.
- Refuse invalid/missing identities and failed decryptions, never initialize a
  replacement identity as an error fallback.
- Preserve cookie, remember-me/expiration, user name and MQTT fields during migration.
  After service startup, identity/login remain strict; MQTT token/endpoint refresh
  is permitted because the authenticated reconnect path renews them.
- Encrypt the original file bytes again with machine DPAPI for rollback storage.
  This lets SYSTEM restore original FCS1 ciphertext without decrypting its inner
  CurrentUser envelope. Verify live migrated data against the prepared FCS2
  equivalent instead.
- Backup, replacement and immutable journal are written and flushed before swap.
- Lock concurrent transactions; reject corrupt backups, changed live files,
  partial staging, redirected journal targets and detected symbolic/reparse links.
- Retain recovery data after commit/restoration. No automatic backup deletion.

## Required caller responsibilities before production integration

1. Select the original Windows user/profile unambiguously and validate elevation
   identity. Handle other profiles, legacy names and fresh-install cases separately.
2. Establish and verify SYSTEM/administrators-only ACLs on the transaction root;
   securely hand off the target profile. `*_in_secured_root` requires this
   precondition: this library does not implement the full Windows ACL policy.
   Close path substitution/hard-link/ACL races before using real credentials.
3. Stop/quiesce the correct service/UI writers before snapshot and mutation; do
   not treat the transaction-directory lock as the Client's session lock.
4. Schedule MSI rollback before any mutation. Include original ACLs, marker,
   registry, autostart and service/binary state in the enclosing transaction.
5. Independently verify expected service path, build, PID/readiness and inventory.
   `commit_after_health_check` verifies session data, not these service checks.
6. Complete commit/rollback/reboot/repair/uninstall behavior in the full MSI;
   test interactive UAC and alternate installing users. Never call nested msiexec.
7. The integrated candidate replaces the external profile prerequisite with
   native fail-closed validation. Broad deployment still requires all above tests.

## Verification

`cargo test --locked` runs the suite; the DPAPI tests are compiled on Windows only
and use real DPAPI against synthetic credentials. No tests read or
rewrite real session contents. `Run-SyntheticTests.ps1` additionally compares
read-only Client baseline hashes and service state before/after execution.

`Run-SyntheticTests.ps1` expects a `migration-tests.exe` beside it and refuses to run
unless `FEILING_SYNTHETIC_TEST_HOST` names the machine it is running on.

These tests do not prove physical power-loss resilience, standard-user ACL
behavior, exact final-package upgrades, or production login/reporting acceptance.
