#!/usr/bin/env python3
"""Traditional Chinese text for the installer's privacy dialog, and checks on that dialog.

wixl crashes on non-ASCII text in dialogs, so the .wxs carries English text and this script puts
the Chinese in afterwards:

  localize-msi.py rtf <notice.txt> <out.rtf>   the notice as RTF (ASCII with \\u escapes) for wixl
  localize-msi.py apply <msi>                  code page 950, Chinese control text, secure properties
  localize-msi.py verify <msi>                 the checks alone

Run `apply` after secure-msi-properties.py and before any hashing, signing or packaging.
"""
import argparse
import subprocess
import tempfile
from pathlib import Path

CODEPAGE = "950"
SECURE = "SecureCustomProperties"
# The choice made in the dialog has to reach the elevated half of the installation.
PASS_TO_SERVER = {"FEILING_INVENTORY", "FEILING_INVENTORY_CHOICE", "FEILING_INVENTORY_SAVED"}
SAVED_OFF = 'FEILING_INVENTORY_SAVED AND FEILING_INVENTORY_SAVED<>"1" AND FEILING_INVENTORY_SAVED<>"#1"'

TEXT = {
    ("PrivacyDlg", "Title"): "{\\FeilingTitle}隱私權說明與資料回報",
    ("PrivacyDlg", "Report"): "回報這台電腦的硬體與軟體清單",
    ("PrivacyDlg", "Note"): "取消勾選後仍可登入、接收通知、更新與使用工具箱；安裝後可在程式的「詳細資訊」頁更改。",
    ("PrivacyDlg", "Install"): "安裝",
    ("PrivacyDlg", "Cancel"): "取消",
    ("FeilingProgressDlg", "Title"): "正在安裝，請稍候…",
    ("FeilingProgressDlg", "Cancel"): "取消",
}

# Keyboard order of each dialog: the first control gets the focus, and the controls must form one
# closed loop (Windows Installer refuses the dialog with error 2834 otherwise). wixl leaves gaps.
TAB_ORDER = {
    "PrivacyDlg": ["Report", "Install", "Cancel", "Policy"],
    "FeilingProgressDlg": ["Cancel"],
}


def rtf(source, output):
    lines = Path(source).read_text(encoding="utf-8").splitlines()
    body = []
    for line in lines:
        piece = []
        for char in line:
            code = ord(char)
            if char in "\\{}":
                piece.append("\\" + char)
            elif code < 128:
                piece.append(char)
            elif code < 0x10000:
                # RTF takes a signed 16-bit number, then one fallback character.
                piece.append(f"\\u{code - 0x10000 if code > 0x7FFF else code}?")
            else:
                raise ValueError(f"Character outside the basic plane in the notice: {char!r}")
        body.append("".join(piece) + "\\par")
    document = ("{\\rtf1\\ansi\\ansicpg950\\deff0{\\fonttbl{\\f0\\fnil\\fcharset136 Microsoft JhengHei;}}"
                "\\f0\\fs18 " + "".join(body) + "}")
    document.encode("ascii")
    Path(output).write_bytes(document.encode("ascii"))


def table(msi, name):
    output = subprocess.check_output(["msiinfo", "export", str(msi), name]).decode("utf-8")
    # Rows end in CR LF; a cell (the RTF notice) may itself contain a bare LF.
    rows = [line.split("\t") for line in output.replace("\0", "").split("\r\n")]
    return [dict(zip(rows[0], row)) for row in rows[3:] if any(row)]


def query(msi, statement):
    subprocess.run(["msibuild", str(msi), "-q", statement], check=True)


def apply(msi):
    for text in TEXT.values():
        text.encode("cp950")
        if "'" in text:
            raise ValueError("Dialog text must not contain an apostrophe")
    with tempfile.TemporaryDirectory() as folder:
        codepage = Path(folder) / "codepage.idt"
        codepage.write_bytes(f"\r\n\r\n{CODEPAGE}\t_ForceCodepage\r\n".encode("ascii"))
        subprocess.run(["msibuild", str(msi), "-i", str(codepage)], check=True)
    for (dialog, control), text in TEXT.items():
        query(msi, f"UPDATE `Control` SET `Text` = '{text}' WHERE `Dialog_` = '{dialog}' AND `Control` = '{control}'")
    for dialog, order in TAB_ORDER.items():
        query(msi, f"UPDATE `Control` SET `Control_Next` = '' WHERE `Dialog_` = '{dialog}'")
        for control, following in zip(order, order[1:] + order[:1]):
            query(msi, f"UPDATE `Control` SET `Control_Next` = '{following}' WHERE `Dialog_` = '{dialog}' AND `Control` = '{control}'")
        query(msi, f"UPDATE `Dialog` SET `Control_First` = '{order[0]}' WHERE `Dialog` = '{dialog}'")
    values = [row["Value"] for row in table(msi, "Property") if row["Property"] == SECURE]
    current = {name for name in (values[0].split(";") if values else []) if name}
    if not PASS_TO_SERVER <= current:
        value = ";".join(sorted(current | PASS_TO_SERVER))
        query(msi, f"UPDATE `Property` SET `Value` = '{value}' WHERE `Property` = '{SECURE}'" if values else
              f"INSERT INTO `Property` (`Property`,`Value`) VALUES ('{SECURE}','{value}')")


def verify(msi):
    def fail(message):
        raise ValueError(f"{msi}: {message}")

    exported = subprocess.check_output(["msiinfo", "export", str(msi), "_ForceCodepage"]).decode("ascii")
    if exported.replace("\0", "").split() != [CODEPAGE, "_ForceCodepage"]:
        fail(f"database code page is not {CODEPAGE}")
    controls = {(row["Dialog_"], row["Control"]): row for row in table(msi, "Control")}
    for key, text in TEXT.items():
        if key not in controls or controls[key]["Text"] != text:
            fail(f"dialog text not applied: {key}")
    dialogs = {row["Dialog"]: row for row in table(msi, "Dialog")}
    for dialog, order in TAB_ORDER.items():
        if dialogs[dialog]["Control_First"] != order[0]:
            fail(f"{dialog}: focus does not start on {order[0]}")
        following = {name: row["Control_Next"] for (owner, name), row in controls.items() if owner == dialog}
        if {name for name, target in following.items() if target} != set(order):
            fail(f"{dialog}: controls outside the keyboard loop have a successor")
        if any(following[control] != after for control, after in zip(order, order[1:] + order[:1])):
            fail(f"{dialog}: keyboard order is not one closed loop")
        for name in (dialogs[dialog]["Control_Default"], dialogs[dialog]["Control_Cancel"]):
            if name and name not in order:
                fail(f"{dialog}: default or cancel control {name} is not reachable")
    report = controls[("PrivacyDlg", "Report")]
    if report["Type"] != "CheckBox" or report["Property"] != "FEILING_INVENTORY":
        fail("the reporting checkbox is not bound to FEILING_INVENTORY")
    policy = controls.get(("PrivacyDlg", "Policy"))
    if not policy or policy["Type"] != "ScrollableText" or "\\u" not in policy["Text"]:
        fail("the privacy notice is missing from the dialog")
    properties = {row["Property"]: row["Value"] for row in table(msi, "Property")}
    if properties.get("FEILING_INVENTORY") != "1":
        fail("reporting must default to on")
    if "FEILING_INVENTORY_CHOICE" in properties or "FEILING_INVENTORY_STATE" in properties:
        fail("the choice and the stored state must not have defaults")
    if not PASS_TO_SERVER <= set(properties.get(SECURE, "").split(";")):
        fail("the reporting properties are not secure properties")
    events = {(row["Dialog_"], row["Control_"], row["Event"], row["Argument"]): row["Condition"]
              for row in table(msi, "ControlEvent")}
    if events.get(("PrivacyDlg", "Install", "[FEILING_INVENTORY_CHOICE]", "1")) != 'FEILING_INVENTORY="1"':
        fail("ticked checkbox does not record choice 1")
    if events.get(("PrivacyDlg", "Install", "[FEILING_INVENTORY_CHOICE]", "0")) != 'FEILING_INVENTORY<>"1"':
        fail("cleared checkbox does not record choice 0")
    if ("PrivacyDlg", "Install", "EndDialog", "Return") not in events:
        fail("the Install button does not continue")
    actions = {row["Action"]: row for row in table(msi, "CustomAction")}
    expected = {"InventoryShowSavedOff": ("FEILING_INVENTORY", ""),
                "InventoryStateOn": ("FEILING_INVENTORY_STATE", "1"),
                "InventoryStateOff": ("FEILING_INVENTORY_STATE", "0")}
    for name, (source, target) in expected.items():
        row = actions.get(name)
        if not row or int(row["Type"]) != 51 or row["Source"] != source or row["Target"] != target:
            fail(f"unexpected property action: {name}")
    ui = {row["Action"]: row for row in table(msi, "InstallUISequence")}
    execute = {row["Action"]: row for row in table(msi, "InstallExecuteSequence")}

    def order(sequence, *names):
        numbers = [int(sequence[name]["Sequence"]) if name in sequence else None for name in names]
        return None not in numbers and numbers == sorted(set(numbers))

    if not order(ui, "AppSearch", "InventoryShowSavedOff", "PrivacyDlg", "FeilingProgressDlg", "ExecuteAction"):
        fail("wrong order in the UI sequence")
    if ui["InventoryShowSavedOff"]["Condition"] != SAVED_OFF or ui["PrivacyDlg"]["Condition"] != "NOT Installed":
        fail("wrong conditions in the UI sequence")
    if not order(execute, "AppSearch", "InventoryStateOn", "InventoryStateOff", "InstallInitialize", "WriteRegistryValues"):
        fail("wrong order in the execute sequence")
    off = f'FEILING_INVENTORY_CHOICE="0" OR (NOT FEILING_INVENTORY_CHOICE AND (FEILING_INVENTORY<>"1" OR ({SAVED_OFF})))'
    on = f'FEILING_INVENTORY_CHOICE="1" OR (NOT FEILING_INVENTORY_CHOICE AND FEILING_INVENTORY="1" AND NOT ({SAVED_OFF}))'
    if execute["InventoryStateOff"]["Condition"] != off or execute["InventoryStateOn"]["Condition"] != on:
        fail("wrong conditions for the stored state")
    if "InventoryShowSavedOff" in execute:
        fail("the saved choice must only pre-set the checkbox, not override the execute sequence")
    registry = [row for row in table(msi, "Registry") if row["Name"] == "InventoryReporting"]
    if (len(registry) != 1 or registry[0]["Root"] != "2" or registry[0]["Key"] != r"SOFTWARE\FeilingClient"
            or registry[0]["Value"] != "[FEILING_INVENTORY_STATE]"):
        fail("the reporting setting is not written to HKLM\\SOFTWARE\\FeilingClient")
    component = [row for row in table(msi, "Component") if row["Component"] == registry[0]["Component_"]]
    if len(component) != 1 or not int(component[0]["Attributes"]) & 256:
        fail("the reporting setting must be written to the 64-bit registry view")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=["rtf", "apply", "verify"])
    parser.add_argument("paths", nargs="+", type=Path)
    arguments = parser.parse_args()
    if arguments.command == "rtf":
        rtf(*arguments.paths)
        return
    (msi,) = arguments.paths
    if arguments.command == "apply":
        apply(msi)
    verify(msi)
    print(f"Privacy dialog verified: {msi}")


if __name__ == "__main__":
    main()
