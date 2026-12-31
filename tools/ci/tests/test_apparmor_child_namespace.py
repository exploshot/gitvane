import re
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]
PROFILE = ROOT / 'packaging/linux/apparmor/gitvane'
UNCONFINED_SHUTDOWN_RULE = 'signal (receive) set=(term, int) peer=unconfined,'
UNCONFINED_KILL_RULE = 'signal (receive) set=(kill) peer=unconfined,'
HELPERS = ('gitvane-cloud-hypervisor', 'gitvane-virtiofsd')
STACKED_DAEMON = 'gitvane//&unconfined'
STACKED_TOOLS = 'gitvane//tools//&unconfined'


class AppArmorChildNamespaceTests(unittest.TestCase):
    def test_sidecar_exec_rules_use_only_exact_named_transitions(self):
        profile = PROFILE.read_text()
        blocks = re.findall(r'^profile ([^ ]+) [^\n]+ \{(.*?)^\}', profile,
                            re.MULTILINE | re.DOTALL)
        self.assertEqual(len(blocks), 3)
        rules = dict(blocks)
        self.assertEqual(len(rules), 3)
        paths = {
            'gitvane': {
                '/usr/lib/GitVane/sidecars/cloud-hypervisor': 'gitvane-cloud-hypervisor',
                '/usr/lib/GitVane/sidecars/virtiofsd': 'gitvane-virtiofsd',
            },
            'gitvane-cloud-hypervisor': {},
            'gitvane-virtiofsd': {},
        }
        self.assertEqual(set(rules), set(paths))
        for name, block in rules.items():
            found = re.findall(r'^\s*(?:(?:allow|deny|audit|owner)\s+)*'
                               r'(/\S+)\s+([A-Za-z]*x)\b([^,\n]*),\s*$', block,
                               re.MULTILINE)
            found = [rule for rule in found if rule[1] not in ('ix', 'Cx', 'rwlkmix')]
            self.assertEqual(len(found), len(paths[name]))
            for path, permission, transition in found:
                self.assertNotRegex(path, r'[\*?\[\]{}]')
                self.assertEqual(permission, 'Px')
                self.assertEqual(transition.strip(), f'-> {paths[name][path]}')
            self.assertEqual({path for path, _, _ in found}, set(paths[name]))

    def test_only_the_two_helpers_attach_to_a_program(self):
        headers = re.findall(r'^profile (.+) \{$', PROFILE.read_text(), re.MULTILINE)
        self.assertEqual(len(headers), 3)
        self.assertEqual(headers, [
            'gitvane flags=(attach_disconnected)',
            'gitvane-cloud-hypervisor /usr/lib/GitVane/sidecars/cloud-hypervisor'
            ' flags=(attach_disconnected)',
            'gitvane-virtiofsd /usr/lib/GitVane/sidecars/virtiofsd'
            ' flags=(attach_disconnected)',
        ])

    def test_spawned_programs_run_in_a_privilege_free_child(self):
        profile = PROFILE.read_text()
        blocks = dict(re.findall(r'^profile ([^ ]+) [^\n]+ \{(.*?)^\}', profile,
                                 re.MULTILINE | re.DOTALL))
        exec_rule = r'^\s*(/\S+)\s+([A-Za-z]*x)\b([^,\n]*),\s*$'
        for name in HELPERS:
            self.assertEqual(re.findall(exec_rule, blocks[name], re.MULTILINE), [])
            self.assertNotRegex(blocks[name], r'change_profile|\brwlk?m?[a-zA-Z]*x\b')
        self.assertNotRegex(blocks['gitvane'], r'change_profile|userns')
        parent, child = blocks['gitvane'].split('  profile tools', 1)
        parent_exec = [m for m in re.findall(exec_rule, parent, re.MULTILINE)
                       if m[1] in ('ix', 'Cx')]
        self.assertEqual(parent_exec, [('/**', 'Cx', ' -> tools')])
        for denied in (r'userns', r'capability', r'ptrace', r'change_profile',
                       r'dbus', r'\bpivot_root', r'\bmount\b'):
            self.assertNotRegex(child, rf'(?m)^\s*{denied}')
        self.assertEqual(re.findall(r'^\s*(signal .*)$', child, re.MULTILINE), [
            'signal (receive) set=(term, int, kill) peer=gitvane,',
            f'signal (receive) set=(term, int, kill) peer={STACKED_DAEMON},',
            'signal peer=gitvane//tools,',
            f'signal peer={STACKED_TOOLS},',
        ])
        self.assertNotRegex(child, r'\b[CPU]?x\b')
        self.assertEqual(
            re.findall(r'^\s*/\S+\s+\S+,$', child, re.MULTILINE),
            ['    /** rwlkmix,'])

    def test_child_namespace_rules_keep_parent_unprivileged(self):
        profile = PROFILE.read_text()
        blocks = re.findall(r'^profile ([^ ]+)(?: [^\n]+)? flags=\(attach_disconnected\) \{(.*?)^\}',
                            profile, re.MULTILINE | re.DOTALL)
        self.assertEqual(len(blocks), 3)
        rules = dict(blocks)
        self.assertEqual(set(rules), {
            'gitvane', 'gitvane-cloud-hypervisor', 'gitvane-virtiofsd'
        })
        for block in rules.values():
            self.assertRegex(block, re.compile(r'^\s*/ r,\s*$', re.MULTILINE))
        self.assertEqual(profile.count('flags=(attach_disconnected)'), 4)
        parent_ptrace = re.findall(r'^\s*ptrace[^\n]*$', rules['gitvane'], re.MULTILINE)
        self.assertEqual(parent_ptrace, [
            '  ptrace (read, readby) peer=gitvane,',
            f'  ptrace (read, readby) peer={STACKED_DAEMON},',
            '  ptrace (read) peer=gitvane-cloud-hypervisor,',
            '  ptrace (read) peer=gitvane-virtiofsd,',
        ])
        self.assertEqual(profile.count(UNCONFINED_SHUTDOWN_RULE), 1)
        self.assertEqual(profile.count(UNCONFINED_KILL_RULE), len(HELPERS))
        self.assertNotRegex(
            profile.replace(UNCONFINED_SHUTDOWN_RULE, '').replace(UNCONFINED_KILL_RULE, ''),
            r'\bpeer\s*=\s*unconfined\b')
        capabilities = {
            name: re.findall(r'^\s*capability ([a-z_]+),\s*$', block, re.MULTILINE)
            for name, block in rules.items()
        }
        self.assertEqual(capabilities['gitvane'], ['sys_ptrace'])
        self.assertEqual(capabilities['gitvane-cloud-hypervisor'], [])
        self.assertEqual(len(capabilities['gitvane-virtiofsd']), 11)
        self.assertEqual(set(capabilities['gitvane-virtiofsd']),
                         {'sys_admin', 'setuid', 'setgid', 'setpcap', 'chown',
                          'dac_override', 'dac_read_search', 'fowner', 'fsetid',
                          'mknod', 'setfcap'})

        mount_rules = {
            name: re.findall(r'^  (?:mount|umount|pivot_root)[^\n]*$', block,
                             re.MULTILINE)
            for name, block in rules.items()
        }
        self.assertEqual(mount_rules['gitvane'], [])
        self.assertEqual(mount_rules['gitvane-cloud-hypervisor'], [])
        self.assertEqual(mount_rules['gitvane-virtiofsd'], [
            '  mount options=(rw, make-rslave) -> /,',
            '  mount fstype=proc options=(rw, nosuid, nodev, noexec, relatime) proc -> /proc/,',
            '  mount options=(rw, bind) /proc/[0-9]*/fd/ -> /proc/,',
            '  mount options=(rw, rbind) /**/gitvane-agent-worktrees/*/checkout/ -> /**/gitvane-agent-worktrees/*/checkout/,',
            '  mount options=(rw, rbind) /**/gitvane-preview-*/ -> /**/gitvane-preview-*/,',
            '  mount options=(rw, rbind) /**/template-*/empty-share/ -> /**/template-*/empty-share/,',
            '  pivot_root /**/,',
            '  umount /,',
        ])

    def test_an_unconfined_app_can_only_kill_the_helpers_and_stop_the_parent(self):
        blocks = re.findall(r'^profile ([^ ]+) [^\n]+ \{(.*?)^\}',
                            PROFILE.read_text(), re.MULTILINE | re.DOTALL)
        self.assertEqual(len(blocks), 3)
        profiles = dict(blocks)
        self.assertEqual(set(profiles), {
            'gitvane', 'gitvane-cloud-hypervisor', 'gitvane-virtiofsd'
        })
        helper_rules = {f'signal peer={name},' for name in HELPERS}
        for name, block in profiles.items():
            with self.subTest(profile=name):
                if name == 'gitvane':
                    block = block.split('  profile tools', 1)[0]
                rules = re.findall(
                    r'\b(?:(?:allow|deny|audit|owner)\s+)*signal\b'
                    r'(?:[^,()]|\([^)]*\))*,', block)
                expected = helper_rules.copy()
                direction = '' if name == 'gitvane' else '(receive) '
                expected |= {f'signal {direction}peer={peer},'
                             for peer in ('gitvane', STACKED_DAEMON)}
                if name == 'gitvane':
                    expected.add(UNCONFINED_SHUTDOWN_RULE)
                    expected.add('signal peer=gitvane//tools,')
                    expected.add(f'signal peer={STACKED_TOOLS},')
                else:
                    expected.add(UNCONFINED_KILL_RULE)
                self.assertEqual(len(rules), len(expected))
                self.assertEqual(set(rules), expected)

    def test_signal_and_ptrace_peers_are_bundled_or_unconfined_shutdown(self):
        profile = PROFILE.read_text()
        peers = {'gitvane', 'gitvane//tools', *HELPERS}
        rules = re.findall(
            r'^\s*(?:(?:allow|deny|audit|owner)\s+)*(?:signal|ptrace)\b[^\n]*$',
            profile, re.MULTILINE)
        self.assertEqual(len(rules), 29)
        stacked = [rule.replace('//&unconfined,', ',') for rule in rules
                   if '//&unconfined,' in rule]
        self.assertEqual(len(stacked), 9)
        self.assertEqual(
            stacked, [rule for rule in rules if re.search(r'peer=gitvane(//tools)?,$', rule)])
        for rule in rules:
            if rule.strip() in (UNCONFINED_SHUTDOWN_RULE, UNCONFINED_KILL_RULE):
                continue
            peer = re.findall(r'\bpeer=(\S+),$', rule)
            self.assertEqual(len(peer), 1)
            self.assertIn(peer[0].removesuffix('//&unconfined'), peers)


if __name__ == '__main__':
    unittest.main()
