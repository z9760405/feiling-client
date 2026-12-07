#!/usr/bin/env python3
"""Mark every AppSearch property as secure in a wixl-built MSI.

wixl ignores Secure="yes" on <Property>, so registry-searched properties are
missing from SecureCustomProperties. Windows Installer then discards them when
a standard user elevates with another account's credentials: AppSearch has
already run in the UI sequence and is not repeated, the elevated execute
sequence sees an empty value, and every launch condition that depends on it is
evaluated against nothing. A required value (the Windows build number) blocks
the install; a blocking flag (pending recovery) silently stops blocking.

Run after wixl and before any hashing, signing or packaging of the MSI.
"""
import argparse
import csv
import io
import subprocess
from pathlib import Path

SECURE = "SecureCustomProperties"


def table(msi, name):
    output = subprocess.check_output(["msiinfo", "export", str(msi), name], text=True)
    rows = list(csv.reader(io.StringIO(output), delimiter="\t", quoting=csv.QUOTE_NONE))
    return [dict(zip(rows[0], row)) for row in rows[3:] if row]


def has_table(msi, name):
    return name in subprocess.check_output(["msiinfo", "tables", str(msi)], text=True).split()


def searched_properties(msi):
    if not has_table(msi, "AppSearch"):
        return set()
    return {row["Property"] for row in table(msi, "AppSearch")}


def secure_properties(msi):
    values = [row["Value"] for row in table(msi, "Property") if row["Property"] == SECURE]
    return {name for name in (values[0].split(";") if values else []) if name}


def missing(msi):
    return sorted(searched_properties(msi) - secure_properties(msi))


def apply(msi):
    required = searched_properties(msi)
    current = secure_properties(msi)
    if required <= current:
        return
    for name in required:
        if not name.replace("_", "").isalnum() or name != name.upper():
            raise ValueError(f"AppSearch property must be a public property: {name}")
    value = ";".join(sorted(current | required))
    query = (f"UPDATE `Property` SET `Value` = '{value}' WHERE `Property` = '{SECURE}'"
             if current else
             f"INSERT INTO `Property` (`Property`,`Value`) VALUES ('{SECURE}','{value}')")
    subprocess.run(["msibuild", str(msi), "-q", query], check=True)


def verify(msi):
    absent = missing(msi)
    if absent:
        raise ValueError("AppSearch properties missing from SecureCustomProperties: " + ", ".join(absent))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("msi", type=Path)
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    if not args.msi.is_file():
        parser.error("MSI not found")
    if not args.verify_only:
        apply(args.msi)
    verify(args.msi)
    print("PASS: AppSearch properties are secure: " + (", ".join(sorted(searched_properties(args.msi))) or "none"))


if __name__ == "__main__":
    main()
