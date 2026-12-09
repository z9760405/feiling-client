"""Packages the Windows 7 Client: update ZIP and MSI from an already built FeilingClient.exe and updater.exe.

Building the two executables is a separate step (see .github/workflows/build.yml). The result is a
candidate: nothing here installs, uploads or publishes it.
"""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET
import zipfile

# HERE holds the WiX template, the channel packer and the installer custom action; REPO is the source root.
HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
VERSION = "0.7.38"
# FEILING_WIN7_OUTPUT_DIR sends a verification run elsewhere; the folder must not exist yet.
OUT = Path(os.environ.get("FEILING_WIN7_OUTPUT_DIR") or REPO / "packages/windows7")
# FEILING_WIN7_APP / FEILING_WIN7_UPDATER name the built executables; the defaults are where the
# local build scripts leave them.
APP = Path(os.environ.get("FEILING_WIN7_APP") or "/tmp/feiling-win7-full-client-target/x86_64-win7-windows-msvc/release/FeilingClient.exe")
FRESH_UPDATER = Path(os.environ.get("FEILING_WIN7_UPDATER") or "/tmp/feiling-win7-updater-target/x86_64-win7-windows-msvc/release/updater.exe")
PRODUCT = "B1ECA541-06A6-4E95-A8E4-B1DB88440738"


def pinned_updater():
    """The updater to ship: the pinned file while its source is unchanged.

    Antivirus allow-lists and false-positive reports follow the file hash, and a rebuild is not
    guaranteed to reproduce it. FEILING_UPDATER_NEW_BASELINE=1 ships the fresh build instead,
    for when the Win7 updater source (release-updater-0736/) has changed, and for builds
    made outside the publisher's tree, where the pinned file is not available.
    """
    if os.environ.get("FEILING_UPDATER_NEW_BASELINE") == "1":
        print("Updater: shipping the fresh build (FEILING_UPDATER_NEW_BASELINE=1).")
        print("Updater: after acceptance, replace client-updater-baseline/windows7 with this build.")
        return FRESH_UPDATER
    baseline = os.environ.get("FEILING_UPDATER_BASELINE_DIR")
    if baseline:
        baseline = Path(baseline)
    else:
        here = HERE
        baseline = next((p / "client-updater-baseline" for p in (here, *here.parents) if (p / "client-updater-baseline/check.py").is_file()), None)
    if baseline is None or not (baseline / "check.py").is_file() or not (baseline / "windows7/updater.exe").is_file():
        raise SystemExit(f"Pinned updater not found (looked in: {baseline}). Set FEILING_UPDATER_BASELINE_DIR, or FEILING_UPDATER_NEW_BASELINE=1 to ship the fresh build.")
    check = subprocess.run(["python3", str(baseline / "check.py"), "--source", "windows7", str(REPO)], capture_output=True, text=True)
    if check.returncode != 0:
        raise SystemExit("Win7 updater source differs from the pinned baseline, so the pinned updater.exe cannot be reused:\n" + check.stdout + check.stderr + "Rebuild with FEILING_UPDATER_NEW_BASELINE=1, then update client-updater-baseline.")
    print("Updater: source unchanged, shipping the pinned updater.exe")
    return baseline / "windows7/updater.exe"


UPDATER = pinned_updater()


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    # Import table and version checks are static checks, not Win7 runtime proof.
    for binary in (APP, UPDATER):
        imports = run("x86_64-w64-mingw32-objdump", "-p", str(binary))
        for forbidden in ("GetSystemTimePreciseAsFileTime", "EventSetInformation", "WaitOnAddress", "WakeByAddress", "GetTempPath2W", "bcryptprimitives.dll"):
            if forbidden.lower() in imports.lower():
                raise ValueError(f"Unsupported import in {binary.name}: {forbidden}")
        strings = run("strings", "-a", str(binary))
        for forbidden in ("Win7 lab build: execution allowed", "Isolated legacy recovery is restricted", "Recovery registration restricted to the authorized Win7 VM"):
            if forbidden in strings:
                raise ValueError(f"Lab host restriction remains: {binary.name}")
    if VERSION + ".0" not in run("x86_64-w64-mingw32-strings", "-el", str(APP)).splitlines():
        raise ValueError("Application VERSIONINFO mismatch")
    OUT.mkdir(parents=True, exist_ok=False)
    stage = OUT / "stage"
    (stage / "assets").mkdir(parents=True)
    shutil.copy2(APP, stage / APP.name)
    shutil.copy2(UPDATER, stage / UPDATER.name)
    for name in ("favicon.ico", "feiling_logo.png", "header.svg", "line_offical_qrcode.png", "tailwind.css", "tailwind.win7.css"):
        shutil.copy2(REPO / "windows7/assets" / name, stage / "assets" / name)
    raw = OUT / "payload.zip"
    with zipfile.ZipFile(raw, "x", zipfile.ZIP_DEFLATED) as archive:
        for file in sorted(stage.rglob("*")):
            if file.is_file(): archive.write(file, file.relative_to(stage).as_posix())
    spec = importlib.util.spec_from_file_location("pack", HERE / "prepare-channel-package.py")
    pack = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(pack)
    update = OUT / f"feiling-client-{VERSION}-windows7-x64.zip"
    pack.prepare(raw, update, VERSION, static_loader=True)
    with zipfile.ZipFile(update) as archive:
        (stage / "win7-release.json").write_bytes(archive.read("win7-release.json"))

    prerequisite = OUT / "Win7Prerequisite.dll"
    run("x86_64-w64-mingw32-gcc", "-shared", "-O2", "-Wall", "-Wextra", "-Werror", "-nostdlib", "-ffreestanding", "-fno-stack-protector", "-Wl,--entry,Win7PrerequisiteEntry", "-o", str(prerequisite), str(HERE / "Win7Prerequisite.c"), "-lmsi", "-lwintrust", "-lcrypt32", "-lversion", "-lshell32", "-ladvapi32", "-lkernel32")
    ns = "http://schemas.microsoft.com/wix/2006/wi"
    ET.register_namespace("", ns)
    tag = lambda name: "{" + ns + "}" + name
    tree = ET.parse(HERE / "major.wxs")
    product = tree.find(tag("Product"))
    previous = product.get("Id")
    product.set("Id", PRODUCT)
    product.set("Version", VERSION)
    for element in product.iter():
        for key, value in list(element.attrib.items()):
            element.set(key, value.replace(previous, PRODUCT))
        if element.tag == tag("Condition") and element.text:
            if "ComputerName" in element.text:
                element.text = "VersionNT = 601 AND ServicePackLevel >= 1 AND MsiNTProductType = 1"
                element.set("Message", "Windows 7 SP1 workstation is required. Use the separate Windows 10/11 installer on modern systems.")
            else:
                element.text = element.text.replace('"0.7.35"', '"' + VERSION + '"').replace(' OR FEILING_DISPLAY_VERSION = "0.7.35-win7.acceptance1"', '')
        if element.tag == tag("Binary") and element.get("Id") == "Win7Prerequisite":
            element.set("SourceFile", str(prerequisite))
    prop = ET.SubElement(product, tag("Property"), Id="SERVICE_PROFILE_PRESENT")
    ET.SubElement(prop, tag("RegistrySearch"), Id="RejectServiceProfile", Root="HKLM", Key="SOFTWARE\\FeilingClient\\Service", Name="ProfilePath", Type="raw", Win64="yes")
    ET.SubElement(product, tag("Condition"), Message="A service-managed Client exists; do not install the Win7 desktop package over it.").text = 'REMOVE~="ALL" OR NOT SERVICE_PROFILE_PRESENT'
    # A finished ZIP-update journal must not outlive the files it describes (see Win7Prerequisite.c).
    ET.SubElement(product, tag("CustomAction"), Id="ArchiveCompletedUpdate", BinaryKey="Win7Prerequisite", DllEntry="ArchiveCompletedUpdate", Execute="deferred", Impersonate="no", Return="ignore")
    ET.SubElement(product.find(tag("InstallExecuteSequence")), tag("Custom"), Action="ArchiveCompletedUpdate", After="InstallFiles").text = 'NOT REMOVE~="ALL"'
    # The privacy dialog and the inventory-reporting setting are the ones of the Windows 10/11
    # installer: take them from its source so the two cannot drift apart.
    desktop = REPO / "desktop"
    modern = ET.parse(desktop / "wix/main-cross.wxs").getroot()
    modern_product = modern.find(tag("Product"))
    inventory = lambda element: "Inventory" in (element.get("Id") or element.get("Action") or "").replace("INVENTORY", "Inventory")
    for name in ("Property", "CustomAction"):
        for element in modern_product.findall(tag(name)):
            if inventory(element): product.append(element)
    product.append(modern_product.find(tag("UIRef")))
    for sequence in modern_product.findall(tag("InstallUISequence")):
        if any(inventory(custom) for custom in sequence): product.append(sequence)
    for sequence in modern_product.findall(tag("InstallExecuteSequence")):
        for custom in sequence.findall(tag("Custom")):
            if inventory(custom): product.find(tag("InstallExecuteSequence")).append(custom)
    setting = [c for c in modern_product.iter(tag("Component")) if c.get("Id") == "InventorySetting"]
    install_dir = [d for d in product.iter(tag("Directory")) if d.get("Id") == "INSTALLDIR"]
    if len(setting) != 1 or len(install_dir) != 1: raise ValueError("Inventory setting component or INSTALLDIR not found")
    install_dir[0].append(setting[0])
    ET.SubElement(product.find(tag("Feature")), tag("ComponentRef"), Id="InventorySetting")
    fragment = modern.find(tag("Fragment"))
    if fragment is None or fragment.find(tag("UI")) is None: raise ValueError("Privacy dialog fragment not found")
    tree.getroot().append(fragment)
    notice = OUT / "privacy-notice.rtf"
    localize = str(desktop / "installer/localize-msi.py")
    run("python3", localize, "rtf", str(desktop / "wix/privacy-notice.zh-TW.txt"), str(notice))
    wxs = OUT / "candidate.wxs"
    tree.write(wxs, encoding="utf-8", xml_declaration=True)
    msi = OUT / f"feiling-client-{VERSION}-windows7-x64.msi"
    run("wixl", "-a", "x64", "--ext", "ui", "-D", "Stage=" + str(stage), "-D", "PrivacyRtf=" + str(notice), "-o", str(msi), str(wxs))
    # wixl drops Secure="yes"; a standard user elevating with admin credentials would
    # otherwise lose WEBVIEW2_VERSION and be told the runtime is missing.
    run("python3", str(desktop / "installer/secure-msi-properties.py"), str(msi))
    # Chinese dialog text; also checks the dialog, the stored setting and their conditions.
    run("python3", localize, "apply", str(msi))
    expected = {p.relative_to(stage).as_posix(): sha(p) for p in stage.rglob("*") if p.is_file()}
    with tempfile.TemporaryDirectory() as temp:
        run("msiextract", "-C", temp, str(msi))
        extracted = Path(temp) / "FeilingClient"
        actual = {p.relative_to(extracted).as_posix(): sha(p) for p in extracted.rglob("*") if p.is_file()}
        if actual != expected: raise ValueError("MSI and ZIP payload differ")
    evidence = dict(version=VERSION, product_code=PRODUCT, msi_sha256=sha(msi), zip_sha256=sha(update), files=expected, runtime_acceptance="NOT_RUN", publication="NOT_AUTHORIZED")
    (OUT / "evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps(evidence, indent=2))


if __name__ == "__main__": main()
