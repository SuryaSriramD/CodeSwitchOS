"""Pure contract tests only; importing run never compiles or starts the fixture."""
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location('command_confinement_fixture', HERE / 'run.py')
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)
MANIFEST = json.loads((HERE / 'expected-boundary.json').read_text())


def encoded(expected, restricted):
    return b''.join(json.dumps({'case': name, 'ok': allowed if restricted else True,
                               'errno': 9 if name == 'inherited_fd_closed' else 0 if allowed or not restricted else 1}).encode()+b'\n'
                    for name, allowed in expected.items())


class Contract(unittest.TestCase):
    def test_complete_control_and_restricted_matrices(self):
        for key in ('leaderCases', 'descendantCases'):
            for restricted in (False, True):
                self.assertTrue(MODULE.matrix(encoded(MANIFEST[key], restricted), MANIFEST[key], restricted))

    def test_rejects_absent_duplicate_or_changed_case(self):
        expected = MANIFEST['leaderCases']
        full = encoded(expected, True)
        lines = full.splitlines(keepends=True)
        self.assertFalse(MODULE.matrix(b''.join(lines[1:]), expected, True))
        self.assertFalse(MODULE.matrix(full+lines[0], expected, True))
        self.assertFalse(MODULE.matrix(full.replace(b'outside_read', b'unknown_read'), expected, True))

    def test_refused_connection_is_not_a_kernel_policy_denial(self):
        expected = MANIFEST['leaderCases']
        full = encoded(expected, True).replace(b'"errno": 1', b'"errno": 61')
        self.assertFalse(MODULE.matrix(full, expected, True))
        self.assertFalse(MODULE.matrix(encoded(expected, False), expected, True))

    def test_partial_framing_and_oversize_are_rejected(self):
        with self.assertRaises(ValueError):
            MODULE.rows(b'{"case":"inside_data_write"}')
        with self.assertRaises(ValueError):
            MODULE.rows(b' '*(MODULE.LIMIT+1)+b'\n')

    def test_only_private_canonical_parameters(self):
        self.assertEqual(MODULE.parameter(Path('/private/tmp/csc-v1-example/restricted/worker')), '/private/tmp/csc-v1-example/restricted/worker')
        for value in ('/Users/any/project', '/private/tmp/csc-v1-foo/../secret', '/private/tmp/csc-v1-foo/"inject'):
            with self.assertRaises(ValueError):
                MODULE.parameter(Path(value))

    def test_evidence_reads_reject_symlinks_hardlinks_and_overflow(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            MODULE.exclusive(root/'file', b'fixture')
            self.assertEqual(MODULE.read_regular(root/'file'), b'fixture')
            (root/'link').symlink_to(root/'file')
            with self.assertRaises(OSError):
                MODULE.read_regular(root/'link')
            with self.assertRaises(ValueError):
                MODULE.read_regular(root/'file', 2)
            os.link(root/'file', root/'hardlink')
            with self.assertRaises(ValueError):
                MODULE.read_regular(root/'file')

    def test_policy_and_manifest_do_not_grant_production_or_auth_egress(self):
        policy = (HERE/'policy.sb').read_text()
        for key in ('executionAvailable', 'productionQualification', 'supportedMacos14ProductContract', 'providerLaunched', 'credentialsGranted', 'networkGranted', 'signingEntitlementsAttested'):
            self.assertIs(MANIFEST[key], False)
        self.assertIn('(deny default)', policy)
        self.assertIn('(deny network*)', policy)
        self.assertIn('(allow process-fork)', policy)
        for forbidden in ('(allow process*)', '(allow network', '(allow mach-', '(allow signal', '(allow sysctl-read)', 'with no-sandbox', '443', '/Users/', '/Library/Keychains'):
            self.assertNotIn(forbidden, policy)
        self.assertIn('descendantQuiescenceVerified', (HERE/'run.py').read_text())


if __name__ == '__main__':
    unittest.main()
