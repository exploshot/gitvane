import json
import re
import subprocess
import tempfile
import unittest
from pathlib import Path


IMAGE = Path(__file__).resolve().parents[3] / 'nix' / 'agent-guest-image.nix'
SETTINGS = '{"toolPermission":"strict"}'
WRITE_SETTINGS = '{"toolPermission":"write"}'
READ_SETTINGS = '{"toolPermission":"read"}'
TOKEN = '.gemini/antigravity-cli/antigravity-oauth-token-unified'
SESSION = TOKEN + '-session'
CONVERSATION = '.gemini/antigravity-cli/conversations/one.db'
HOOKS = '.gemini/config/hooks.json'
WRITTEN = {'.gemini/antigravity-cli/settings.json', '.gemini/config/mcp_config.json', HOOKS}


class AntigravityLauncherTests(unittest.TestCase):
    def launch(self, root, **variables):
        body = IMAGE.read_text(encoding='utf-8').split('writeScriptBin "agy" \'\'\n', 1)[1]
        script = body.split("\n  '';", 1)[0].replace("''${", '${')
        (root / 'settings.json').write_text(SETTINGS)
        script = script.replace('${antigravityPermissions}', str(root))
        (root / 'write').mkdir(exist_ok=True)
        (root / 'write' / 'settings.json').write_text(WRITE_SETTINGS)
        script = script.replace('${antigravityWritePermissions}', str(root / 'write'))
        (root / 'read').mkdir(exist_ok=True)
        (root / 'read' / 'settings.json').write_text(READ_SETTINGS)
        script = script.replace('${antigravityReadPermissions}', str(root / 'read'))
        script = script.replace('/run/gitvane', str(root))
        script = re.sub(r'\$\{(busybox|pkgs\.cacert)\}', '', script)
        program = root / 'antigravity' / 'antigravity'
        program.parent.mkdir(exist_ok=True)
        program.write_text('#!/bin/sh\n[ -z "${GITVANE_ANTIGRAVITY_FILES+set}" ]\n')
        program.chmod(0o700)
        launcher = root / 'agy'
        launcher.write_text(script.lstrip())
        subprocess.run(['/bin/sh', str(launcher)], check=True, env={
            'PATH': '/bin:/usr/bin', 'GITVANE_ANTIGRAVITY_MCP': '{"mcpServers":{}}', **variables})
        home = root / 'antigravity-home'
        return {str(path.relative_to(home)) for path in home.rglob('*') if not path.is_dir()}

    def test_a_launch_keeps_only_the_sign_in_and_the_conversations(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            home = root / 'antigravity-home'
            home.mkdir()
            self.assertEqual(self.launch(root), WRITTEN)
            outside = root / 'outside'
            outside.write_text('untouched')
            for name in (TOKEN, SESSION, CONVERSATION, '.gemini/config/plugins/run.sh', '.profile',
                         '.gemini/antigravity-cli/brain/one/plan.md'):
                (home / name).parent.mkdir(parents=True, exist_ok=True)
                (home / name).write_text(name)
            (home / HOOKS).chmod(0o600)
            (home / HOOKS).write_text('{"planted":{}}')
            settings = home / '.gemini/antigravity-cli/settings.json'
            settings.unlink()
            settings.symlink_to(outside)
            (home / CONVERSATION).with_name('link.db').symlink_to(outside)
            self.assertEqual(self.launch(root), WRITTEN | {TOKEN, SESSION, CONVERSATION})
            self.assertEqual((home / TOKEN).read_text(), TOKEN)
            self.assertEqual((home / SESSION).read_text(), SESSION)
            self.assertEqual(json.loads((home / HOOKS).read_text()), {})
            self.assertEqual(settings.read_text(), SETTINGS)
            self.assertEqual(outside.read_text(), 'untouched')

    def test_only_the_read_and_write_values_pick_file_permissions(self):
        cases = [({}, SETTINGS), ({'GITVANE_ANTIGRAVITY_FILES': ''}, SETTINGS),
                 ({'GITVANE_ANTIGRAVITY_FILES': 'all'}, SETTINGS),
                 ({'GITVANE_ANTIGRAVITY_FILES': 'read'}, READ_SETTINGS),
                 ({'GITVANE_ANTIGRAVITY_FILES': 'write'}, WRITE_SETTINGS)]
        for variables, expected in cases:
            with self.subTest(variables=variables), tempfile.TemporaryDirectory() as directory:
                root = Path(directory).resolve()
                self.launch(root, **variables)
                settings = root / 'antigravity-home/.gemini/antigravity-cli/settings.json'
                self.assertEqual(settings.read_text(), expected)

    def test_a_link_in_place_of_the_token_or_its_directory_is_removed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            home = root / 'antigravity-home'
            outside = root / 'outside'
            outside.mkdir()
            (outside / Path(TOKEN).name).write_text('untouched')
            (home / '.gemini').mkdir(parents=True)
            (home / '.gemini/antigravity-cli').symlink_to(outside)
            self.assertEqual(self.launch(root), WRITTEN)
            self.assertEqual([path.name for path in outside.iterdir()], [Path(TOKEN).name])

    def test_a_link_in_place_of_a_sign_in_file_is_removed(self):
        for name in (TOKEN, SESSION):
            with self.subTest(name), tempfile.TemporaryDirectory() as directory:
                root = Path(directory).resolve()
                home = root / 'antigravity-home'
                outside = root / 'outside'
                outside.write_text('untouched')
                (home / name).parent.mkdir(parents=True)
                (home / name).symlink_to(outside)
                self.assertEqual(self.launch(root), WRITTEN)
                self.assertEqual(outside.read_text(), 'untouched')


    def test_the_read_permissions_give_the_checkout_and_no_writing_shell_or_web(self):
        image = IMAGE.read_text(encoding='utf-8')
        rules = image.split('antigravityReadPermissions = ', 1)[1].split('\n  });', 1)[0]
        allowed = rules.split('allow = [', 1)[1].split(']', 1)[0].split()
        self.assertEqual(allowed, ['"mcp(*)"', '"read_file(/worktree)"'])
        for denied in ('command(*)', 'unsandboxed(*)', 'write_file(*)', 'read_url(*)',
                       'execute_url(*)'):
            self.assertIn(f'"{denied}"', rules)
        self.assertIn('map (path: "read_file(${path})") antigravityPrivatePaths', rules)
        private = image.split('antigravityPrivatePaths = [', 1)[1].split(']', 1)[0].split()
        self.assertLessEqual({'"/run/gitvane"', '"/proc"'}, set(private))


if __name__ == '__main__':
    unittest.main()
