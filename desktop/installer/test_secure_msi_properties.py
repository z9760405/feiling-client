"""Build throwaway MSIs with wixl and check the secure-property post-processing.

Table-level regression only; not a substitute for a standard-user install on Windows.
"""
import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location(
    "secure", Path(__file__).with_name("secure-msi-properties.py"))
secure = importlib.util.module_from_spec(spec)
spec.loader.exec_module(secure)

SEARCH = """<Property Id="FEILING_WINDOWS_BUILD" Secure="yes">
  <RegistrySearch Id="Build" Root="HKLM" Key="SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"
                  Name="CurrentBuildNumber" Type="raw" Win64="yes" /></Property>
<Property Id="FEILING_UPDATE_PENDING">
  <RegistrySearch Id="Pending" Root="HKLM" Key="Software\\FeilingClient\\Service"
                  Name="UpdatePending" Type="raw" Win64="yes" /></Property>"""
UPGRADE = '<MajorUpgrade AllowSameVersionUpgrades="yes" DowngradeErrorMessage="newer" />'
WXS = """<?xml version="1.0" encoding="UTF-8"?>
<Wix xmlns="http://schemas.microsoft.com/wix/2006/wi">
  <Product Id="*" Name="T" UpgradeCode="12345678-1234-1234-1234-1234567890AB"
           Manufacturer="T" Language="1033" Version="1.0.0">
    <Package Id="*" InstallerVersion="500" Compressed="yes" InstallScope="perMachine" />
    {upgrade}
    <MediaTemplate EmbedCab="yes" />
    {search}
    <Directory Id="TARGETDIR" Name="SourceDir"><Directory Id="ProgramFiles64Folder">
      <Directory Id="INSTALLDIR" Name="T">
        <Component Id="C" Guid="*" Win64="yes"><File Id="F" Source="{payload}" KeyPath="yes" /></Component>
      </Directory></Directory></Directory>
    <Feature Id="M" Level="1"><ComponentRef Id="C" /></Feature>
  </Product>
</Wix>"""


class SecureProperties(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)

    def build(self, search=SEARCH, upgrade=UPGRADE):
        root = Path(self.temp.name)
        payload = root / "payload.txt"
        payload.write_text("payload")
        wxs = root / "t.wxs"
        wxs.write_text(WXS.format(search=search, upgrade=upgrade, payload=payload))
        msi = root / "t.msi"
        subprocess.run(["wixl", "--arch", "x64", "-o", str(msi), str(wxs)], check=True, capture_output=True)
        return msi

    def test_wixl_drops_the_secure_attribute(self):
        msi = self.build()
        self.assertEqual(secure.missing(msi), ["FEILING_UPDATE_PENDING", "FEILING_WINDOWS_BUILD"])
        with self.assertRaises(ValueError):
            secure.verify(msi)

    def test_apply_adds_searched_properties_and_keeps_upgrade_ones(self):
        msi = self.build()
        before = secure.secure_properties(msi)
        self.assertTrue(before)
        secure.apply(msi)
        secure.verify(msi)
        self.assertEqual(secure.secure_properties(msi),
                         before | {"FEILING_UPDATE_PENDING", "FEILING_WINDOWS_BUILD"})

    def test_apply_is_idempotent_and_keeps_the_payload(self):
        msi = self.build()
        secure.apply(msi)
        first = secure.secure_properties(msi)
        secure.apply(msi)
        self.assertEqual(secure.secure_properties(msi), first)
        out = Path(self.temp.name) / "out"
        subprocess.run(["msiextract", "-C", str(out), str(msi)], check=True, capture_output=True)
        self.assertEqual([p.read_text() for p in out.rglob("payload.txt")], ["payload"])

    def test_package_without_an_existing_secure_list(self):
        msi = self.build(upgrade="")
        self.assertEqual(secure.secure_properties(msi), set())
        secure.apply(msi)
        secure.verify(msi)

    def test_package_without_registry_searches_is_left_alone(self):
        msi = self.build(search="")
        before = msi.read_bytes()
        secure.apply(msi)
        secure.verify(msi)
        self.assertEqual(msi.read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
