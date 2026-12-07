"""Exercise transaction ordering against the actual candidate tables."""
import copy
import importlib.util
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('checker', Path(__file__).with_name('check-msi-transaction.py'))
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
MSI = Path(sys.argv.pop(1))
TABLES = {name: checker.table(MSI, name) for name in
          ('InstallExecuteSequence', 'LaunchCondition', 'CustomAction')}


class TransactionTests(unittest.TestCase):
    def setUp(self):
        self.tables = copy.deepcopy(TABLES)

    def check(self):
        with patch.object(checker, 'table', side_effect=lambda _, name: self.tables[name]):
            checker.verify(MSI)

    def sequence(self, action, value):
        next(row for row in self.tables['InstallExecuteSequence'] if row['Action'] == action)['Sequence'] = str(value)

    def test_actual_candidate(self):
        self.check()

    def test_removal_before_transaction_rejected(self):
        self.sequence('RemoveExistingProducts', 1401)
        with self.assertRaises(ValueError):
            self.check()

    def test_removal_before_checkpoint_rejected(self):
        self.sequence('RemoveExistingProducts', 1513)
        with self.assertRaises(ValueError):
            self.check()

    def test_unexecuted_checkpoint_rejected(self):
        self.sequence('InstallExecute', 1599)
        with self.assertRaises(ValueError):
            self.check()

    def test_protected_file_preparation_as_user_rejected(self):
        # Legacy DPAPI impersonation is now scoped inside the native action;
        # protected filesystem access must not use the installer's user token.
        next(row for row in self.tables['CustomAction'] if row['Action'] == 'MsiPrepareSession')['Type'] = '1025'
        with self.assertRaises(ValueError):
            self.check()

    def test_commit_before_health_rejected(self):
        self.sequence('MsiCommitProfile', 6100)
        with self.assertRaises(ValueError):
            self.check()

    def test_health_before_service_start_rejected(self):
        self.sequence('MsiCheckHealth', 5800)
        with self.assertRaises(ValueError):
            self.check()

    def test_disabled_rollback_guard_required(self):
        self.tables['LaunchCondition'] = [row for row in self.tables['LaunchCondition']
                                          if row['Condition'] != 'NOT RollbackDisabled']
        with self.assertRaises(ValueError):
            self.check()


if __name__ == '__main__':
    unittest.main()
