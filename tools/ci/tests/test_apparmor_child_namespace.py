import posixpath
import re
import unittest
from pathlib import Path

INPUTS = (
    'crates/agents/src/microvm/linux.rs',
    'crates/agents/src/microvm/preview.rs',
    'crates/cli/src/commands/preview.rs',
    'crates/git-engine/src/agent_worktrees.rs',
    'crates/gitvane-core/src/agent_run_setup.rs',
    'crates/workspace-runtime/src/agent_run_microvm.rs',
    'packaging/linux/apparmor/gitvane',
)


ROOT = Path(__file__).resolve().parents[3]
PROFILE = ROOT / 'packaging/linux/apparmor/gitvane'
GUI_LAUNCH = ROOT / 'crates/gitvane-core/src/agent_run_setup.rs'
CLI_LAUNCH = ROOT / 'crates/cli/src/commands/preview.rs'
SIDECAR_LAUNCH = ROOT / 'crates/workspace-runtime/src/agent_run_microvm.rs'
AGENT_WORKTREES = ROOT / 'crates/git-engine/src/agent_worktrees.rs'
PREVIEW = ROOT / 'crates/agents/src/microvm/preview.rs'
LINUX_BACKEND = ROOT / 'crates/agents/src/microvm/linux.rs'
UNCONFINED_SHUTDOWN_RULE = 'signal (receive) set=(term, int) peer=unconfined,'


def string_constant(source: str, name: str) -> str:
    matches = re.findall(rf'const {name}: &str = "([^"]+)";', source)
    if len(matches) != 1:
        raise AssertionError(f'expected one {name}, found {len(matches)}')
    return matches[0]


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
            'gitvane-cloud-hypervisor': {
                '/usr/lib/GitVane/sidecars/cloud-hypervisor': 'gitvane-cloud-hypervisor',
            },
            'gitvane-virtiofsd': {
                '/usr/lib/GitVane/sidecars/virtiofsd': 'gitvane-virtiofsd',
            },
        }
        self.assertEqual(set(rules), set(paths))
        for name, block in rules.items():
            found = re.findall(r'^\s*(?:(?:allow|deny|audit|owner)\s+)*'
                               r'(/\S+)\s+([A-Za-z]*x)\b([^,\n]*),\s*$', block,
                               re.MULTILINE)
            found = [rule for rule in found if rule[1] not in ('ix', 'Cx', 'rwlkmix')]
            self.assertEqual(len(found), len(paths[name]))
            self.assertGreater(len(found), 0)
            for path, permission, transition in found:
                self.assertNotRegex(path, r'[\*?\[\]{}]')
                self.assertEqual(permission, 'Px')
                self.assertEqual(transition.strip(), f'-> {paths[name][path]}')
            self.assertEqual({path for path, _, _ in found}, set(paths[name]))

    def test_spawned_programs_run_in_a_privilege_free_child(self):
        profile = PROFILE.read_text()
        blocks = dict(re.findall(r'^profile ([^ ]+) [^\n]+ \{(.*?)^\}', profile,
                                 re.MULTILINE | re.DOTALL))
        exec_rule = r'^\s*(/\S+)\s+([A-Za-z]*x)\b([^,\n]*),\s*$'
        for name in ('gitvane-cloud-hypervisor', 'gitvane-virtiofsd'):
            self.assertEqual(
                [m for m in re.findall(exec_rule, blocks[name], re.MULTILINE)
                 if m[1] in ('ix', 'Cx')], [])
        parent, child = blocks['gitvane'].split('  profile tools', 1)
        parent_exec = [m for m in re.findall(exec_rule, parent, re.MULTILINE)
                       if m[1] in ('ix', 'Cx')]
        self.assertEqual(parent_exec, [
            ('/usr/bin/bwrap', 'ix', ''), ('/**', 'Cx', ' -> tools')])
        for denied in (r'userns', r'capability', r'ptrace', r'change_profile',
                       r'dbus', r'\bpivot_root', r'\bmount\b'):
            self.assertNotRegex(child, rf'(?m)^\s*{denied}')
        self.assertNotRegex(child, r'\b[CPU]?x\b')
        self.assertEqual(
            re.findall(r'^\s*/\S+\s+\S+,$', child, re.MULTILINE),
            ['    /** rwlkmix,'])

    def test_sidecar_attachments_follow_both_installed_launch_paths(self):
        gui = GUI_LAUNCH.read_text()
        cli = CLI_LAUNCH.read_text()
        sidecar = SIDECAR_LAUNCH.read_text()
        gui_root = posixpath.normpath(posixpath.join(
            '/usr/bin', string_constant(gui, 'LINUX_LIB_DIRECTORY'),
            string_constant(gui, 'LINUX_RESOURCE_DIRECTORY')))
        cli_root = posixpath.normpath(posixpath.join(
            '/usr/bin', string_constant(cli, 'LINUX_BUNDLE_RESOURCES')))
        self.assertEqual(gui_root, cli_root)
        self.assertEqual(gui_root, '/usr/lib/GitVane')
        sidecar_dir = string_constant(sidecar, 'SIDECAR_DIRECTORY')
        self.assertEqual(sidecar_dir, 'sidecars')
        names = ('cloud-hypervisor', 'virtiofsd')
        self.assertEqual(len(names), 2)
        for name in names:
            self.assertTrue(name)
        attached = re.findall(r'^profile (gitvane-[^ ]+) (/[^ ]+) flags=',
                              PROFILE.read_text(), re.MULTILINE)
        self.assertEqual(len(attached), 2)
        self.assertEqual(dict(attached), {
            f'gitvane-{name}': f'{gui_root}/{sidecar_dir}/{name}' for name in names
        })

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
        self.assertEqual(profile.count('flags=(attach_disconnected)'), 4)
        parent_ptrace = re.findall(r'^\s*ptrace[^\n]*$', rules['gitvane'], re.MULTILINE)
        self.assertEqual(parent_ptrace, [
            '  ptrace (read, readby) peer=gitvane,',
            '  ptrace (read) peer=gitvane-cloud-hypervisor,',
            '  ptrace (read) peer=gitvane-virtiofsd,',
        ])
        self.assertEqual(profile.count(UNCONFINED_SHUTDOWN_RULE), 1)
        self.assertNotRegex(
            profile.replace(UNCONFINED_SHUTDOWN_RULE, '', 1),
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

    def test_recursive_bind_mounts_follow_share_directory_layouts(self):
        profile = PROFILE.read_text()
        bindings = re.findall(
            r'^\s*mount options=\(rw, rbind\) (\S+) -> (\S+),$',
            profile, re.MULTILINE)
        self.assertEqual(len(bindings), 3)
        self.assertEqual(string_constant(AGENT_WORKTREES.read_text(),
                                         'AGENT_WORKTREE_DIRECTORY'), 'gitvane-agent-worktrees')
        self.assertEqual(string_constant(AGENT_WORKTREES.read_text(),
                                         'AGENT_CHECKOUT_DIRECTORY'), 'checkout')
        self.assertEqual(string_constant(PREVIEW.read_text(),
                                         'PREVIEW_SHARE_PREFIX'), 'gitvane-preview-')
        self.assertEqual(string_constant(LINUX_BACKEND.read_text(),
                                         'SNAPSHOT_SHARE'), 'empty-share')
        for source, destination in bindings:
            self.assertEqual(source, destination)
        self.assertEqual({source for source, _ in bindings}, {
            '/**/gitvane-agent-worktrees/*/checkout/',
            '/**/gitvane-preview-*/',
            '/**/template-*/empty-share/',
        })

    def test_unconfined_signal_receive_is_limited_to_parent_term_and_int(self):
        blocks = re.findall(r'^profile ([^ ]+) [^\n]+ \{(.*?)^\}',
                            PROFILE.read_text(), re.MULTILINE | re.DOTALL)
        self.assertEqual(len(blocks), 3)
        profiles = dict(blocks)
        self.assertEqual(set(profiles), {
            'gitvane', 'gitvane-cloud-hypervisor', 'gitvane-virtiofsd'
        })
        bundled_rules = {f'signal peer={name},' for name in profiles}
        for name, block in profiles.items():
            with self.subTest(profile=name):
                if name == 'gitvane':
                    block = block.split('  profile tools', 1)[0]
                rules = re.findall(
                    r'\b(?:(?:allow|deny|audit|owner)\s+)*signal\b'
                    r'(?:[^,()]|\([^)]*\))*,', block)
                expected = bundled_rules.copy()
                if name == 'gitvane':
                    expected.add(UNCONFINED_SHUTDOWN_RULE)
                    expected.add('signal peer=gitvane//tools,')
                self.assertEqual(len(rules), len(expected))
                self.assertEqual(set(rules), expected)

    def test_signal_and_ptrace_peers_are_bundled_or_unconfined_shutdown(self):
        profile = PROFILE.read_text()
        peers = {'gitvane', 'gitvane-cloud-hypervisor', 'gitvane-virtiofsd'}
        rules = re.findall(
            r'^\s*(?:(?:allow|deny|audit|owner)\s+)*(?:signal|ptrace)\b[^\n]*$',
            profile, re.MULTILINE)
        self.assertEqual(len(rules), 18)
        for rule in rules:
            if rule.strip() == UNCONFINED_SHUTDOWN_RULE:
                continue
            peer = re.findall(r'\bpeer=([A-Za-z0-9-]+)\b', rule)
            self.assertEqual(len(peer), 1)
            self.assertIn(peer[0], peers)
            self.assertTrue(rule.rstrip().endswith(','))


if __name__ == '__main__':
    unittest.main()
