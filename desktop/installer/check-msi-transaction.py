#!/usr/bin/env python3
"""Enforce the actual MSI tables, not unsupported wixl source attributes."""
import argparse
import csv
import io
import subprocess
from pathlib import Path


def table(msi, name):
    output = subprocess.check_output(["msiinfo", "export", str(msi), name], text=True)
    rows = list(csv.reader(io.StringIO(output), delimiter="\t"))
    if len(rows) < 3:
        raise ValueError(f"Invalid MSI table: {name}")
    return [dict(zip(rows[0], row)) for row in rows[3:] if row]


def verify(msi):
    sequence = {row["Action"]: int(row["Sequence"]) for row in table(msi, "InstallExecuteSequence")}
    if not (sequence["InstallInitialize"] < sequence["InstallExecute"] < sequence["RemoveExistingProducts"]
            < sequence["ProcessComponents"] < sequence["InstallFinalize"]):
        raise ValueError("Old product removal must follow the executed recovery checkpoint")
    conditions = {row["Condition"] for row in table(msi, "LaunchCondition")}
    if "NOT RollbackDisabled" not in conditions:
        raise ValueError("Service MSI must refuse disabled rollback")
    expected = {"MsiInitialize": 1, "MsiSnapshot": 3073, "MsiPrepareSession": 3073,
                "MsiApplyProfile": 3073, "MsiRestoreProfile": 3329,
                "MsiCheckHealth": 3073, "MsiCommitProfile": 3585}
    actions = {row["Action"]: row for row in table(msi, "CustomAction")}
    for name, kind in expected.items():
        if int(actions[name]["Type"]) != kind or actions[name]["Source"] != "ProfileMigration":
            raise ValueError(f"Incorrect migration action execution context: {name}")
    if not (sequence["MsiInitialize"] < sequence["InstallInitialize"]
            < sequence["MsiRestoreProfile"] < sequence["MsiSnapshot"]
            < sequence["MsiPrepareSession"] < sequence["MsiApplyProfile"]
            < sequence["InstallExecute"] < sequence["RemoveExistingProducts"]):
        raise ValueError("Recovery checkpoint must execute before removing the old product")
    if not (sequence["StartServices"] < sequence["MsiCheckHealth"]
            < sequence["MsiCommitProfile"] < sequence["InstallFinalize"]):
        raise ValueError("Invalid health/commit ordering")
    if not (sequence["InstallServices"] < sequence["ConfigureServiceRecovery"] < sequence["StartServices"]):
        raise ValueError("Invalid service recovery action order")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("msi", type=Path)
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    if not args.msi.is_file():
        parser.error("MSI not found")
    if not args.verify_only:
        # Execute protected snapshots before old-product removal, without ending
        # the transaction. RemoveExistingProducts after InstallExecute is a
        # documented legal boundary; merely scheduling deferred actions is not.
        subprocess.run(["msibuild", str(args.msi), "-q",
                        "INSERT INTO `InstallExecuteSequence` (`Action`,`Sequence`) "
                        "VALUES ('InstallExecute',1514)"], check=True)
        subprocess.run(["msibuild", str(args.msi), "-q",
                        "UPDATE `InstallExecuteSequence` SET `Sequence` = 1515 "
                        "WHERE `Action` = 'RemoveExistingProducts'"], check=True)
    verify(args.msi)
    print("PASS: MSI transaction, impersonation, rollback and health sequencing verified")


if __name__ == "__main__":
    main()
