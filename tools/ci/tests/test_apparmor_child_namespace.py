import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
PROFILE = ROOT / 'src-tauri/linux/apparmor/gitvane'


class AppArmorChildNamespaceTests(unittest.TestCase):
    def test_child_namespace_rules_keep_parent_unprivileged(self):
        profile = PROFILE.read_text()
        blocks = re.findall(r'^profile ([^ ]+) [^\n]+ flags=\(attach_disconnected\) \{(.*?)^\}',
                            profile, re.MULTILINE | re.DOTALL)
        self.assertEqual(len(blocks), 3)
        rules = dict(blocks)
        self.assertEqual(set(rules), {
            'gitvane', 'gitvane-cloud-hypervisor', 'gitvane-virtiofsd'
        })
        for block in rules.values():
            self.assertRegex(block, re.compile(r'^\s*/ r,\s*$', re.MULTILINE))
        self.assertEqual(profile.count('flags=(attach_disconnected)'), 3)
        self.assertRegex(rules['gitvane'],
                         re.compile(r'^\s*ptrace \(read, readby\) peer=gitvane,\s*$', re.MULTILINE))
        self.assertNotRegex(profile, r'\bpeer\s*=\s*unconfined\b')
        capabilities = {
            name: re.findall(r'^\s*capability ([a-z_]+),\s*$', block, re.MULTILINE)
            for name, block in rules.items()
        }
        self.assertEqual(capabilities['gitvane'], [])
        self.assertEqual(capabilities['gitvane-cloud-hypervisor'], [])
        self.assertEqual(len(capabilities['gitvane-virtiofsd']), 3)
        self.assertEqual(set(capabilities['gitvane-virtiofsd']),
                         {'sys_admin', 'setuid', 'setgid'})


if __name__ == '__main__':
    unittest.main()
