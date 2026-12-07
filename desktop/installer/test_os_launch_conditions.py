"""Source-level guard regression; not a substitute for Windows MSI execution."""
import unittest
from pathlib import Path
import xml.etree.ElementTree as ET


class OsLaunchConditions(unittest.TestCase):
    def setUp(self):
        root = ET.parse(Path(__file__).resolve().parents[1] / 'wix/main-cross.wxs')
        self.conditions = {
            node.text: node.attrib['Message']
            for node in root.findall('.//{http://schemas.microsoft.com/wix/2006/wi}Condition')
            if 'Message' in node.attrib
        }

    def test_architecture_has_its_own_error(self):
        self.assertIn('64-bit', self.conditions['VersionNT64'])

    def test_missing_build_does_not_recommend_win7(self):
        message = self.conditions['NOT VersionNT64 OR FEILING_WINDOWS_BUILD']
        self.assertIn('Unable to read', message)
        self.assertIn('Do not switch', message)

    def test_build_guard_only_applies_when_build_exists(self):
        expression = ('NOT VersionNT64 OR NOT FEILING_WINDOWS_BUILD OR '
                      'FEILING_WINDOWS_BUILD >= 10240')
        self.assertIn(expression, self.conditions)

    def test_misleading_combined_error_removed(self):
        self.assertFalse(any('Use the separate Windows 7 installer' in message
                             for message in self.conditions.values()))


if __name__ == '__main__':
    unittest.main()
