"""Add the Win7 channel manifest to an already built, isolated update ZIP.

This does not build binaries, install software, publish, or modify its input.
The caller must separately verify the binary's actual product version.
"""
import argparse
import hashlib
import json
import re
import zipfile
from pathlib import Path


def prepare(source, output, version, static_loader=False):
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", version):
        raise ValueError("Invalid version")
    if source.stat().st_size > 96 * 1024 * 1024:
        raise ValueError("Package exceeds 96 MiB")
    files = {}
    seen = set()
    expanded = 0
    with zipfile.ZipFile(source) as archive:
        if not 1 <= len(archive.infolist()) <= 63:
            raise ValueError("Invalid entry count")
        for entry in archive.infolist():
            name = entry.filename
            parts = name.split("/")
            if (entry.is_dir() or not name.isascii() or len(name) > 200
                    or any(c in name for c in '\\:*?"<>|')
                    or any(ord(c) < 32 or ord(c) == 127 for c in name)
                    or any(p in ("", ".", "..") or p.endswith((".", " ")) for p in parts)
                    or any(re.fullmatch(r"CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]", p.split(".")[0].upper()) for p in parts)
                    or name.lower() in seen or name.lower() == "win7-release.json"
                    or ((entry.external_attr >> 16) & 0o170000) not in (0, 0o100000)):
                raise ValueError(f"Unsafe package entry: {name}")
            seen.add(name.lower())
            expanded += entry.file_size
            if expanded > 256 * 1024 * 1024:
                raise ValueError("Expanded package exceeds 256 MiB")
            files[name] = archive.read(entry)
    for name in seen:
        parts = name.split("/")
        if any("/".join(parts[:i]) in seen for i in range(1, len(parts))):
            raise ValueError("File/directory collision")
    required = {"FeilingClient.exe", "updater.exe"}
    if not static_loader:
        required.add("WebView2Loader.dll")
    if not required <= files.keys():
        raise ValueError("Missing Win7 payload")
    for name, data in files.items():
        if name.lower().endswith((".exe", ".dll")):
            offset = int.from_bytes(data[60:64], "little")
            if len(data) < 64 or data[:2] != b"MZ" or data[offset:offset+6] != b"PE\0\0\x64\x86":
                raise ValueError(f"Not x64 PE: {name}")
    manifest = dict(schema=1, platform="windows7", architecture="x64", version=version,
                    webview2_loader_static=static_loader,
                    files={name: hashlib.sha256(data).hexdigest() for name, data in files.items()})
    with zipfile.ZipFile(output, "x", compression=zipfile.ZIP_DEFLATED) as archive:
        for name, data in sorted(files.items()):
            archive.writestr(name, data)
        archive.writestr("win7-release.json", json.dumps(manifest, sort_keys=True))
    if output.stat().st_size > 96 * 1024 * 1024:
        output.unlink()
        raise ValueError("Output exceeds 96 MiB")
    print(json.dumps({"file": str(output), "size": output.stat().st_size,
                      "sha256": hashlib.sha256(output.read_bytes()).hexdigest()}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("version")
    parser.add_argument("--static-loader", action="store_true", help="Only for independently verified static-loader builds")
    args = parser.parse_args()
    prepare(args.source, args.output, args.version, args.static_loader)
