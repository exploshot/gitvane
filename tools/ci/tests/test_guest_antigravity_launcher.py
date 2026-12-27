import json
import re
import subprocess
import tempfile
import unittest
from pathlib import Path


IMAGE = Path(__file__).resolve().parents[3] / 'nix' / 'agent-guest-image.nix'
SETTINGS = '{"toolPermission":"strict"}'
TOKEN = '.gemini/antigravity-cli/antigravity-oauth-token'
CONVERSATION = '.gemini/antigravity-cli/conversations/one.db'
HOOKS = '.gemini/config/hooks.json'
WRITTEN = {'.gemini/antigravity-cli/settings.json', '.gemini/config/mcp_config.json', HOOKS}


class AntigravityLauncherTests(unittest.TestCase):
    def launch(self, root, extra=()):
        body = IMAGE.read_text(encoding='utf-8').split('writeScriptBin "agy" \'\'\n', 1)[1]
        script = body.split("\n  '';", 1)[0].replace("''${", '${')
        (root / 'settings.json').write_text(SETTINGS)
        script = script.replace('${antigravityPermissions}', str(root))
        script = script.replace('/run/gitvane', str(root))
        script = re.sub(r'\$\{(busybox|pkgs\.cacert)\}', '', script)
        program = root / 'antigravity' / 'antigravity'
        program.parent.mkdir(exist_ok=True)
        program.write_text('#!/bin/sh\nexit 0\n')
        program.chmod(0o700)
        launcher = root / 'agy'
        launcher.write_text(script.lstrip())
        subprocess.run(['/bin/sh', str(launcher)], check=True, env={
            'PATH': f'{root}/tools:/bin:/usr/bin', 'GITVANE_ANTIGRAVITY_MCP': '{"mcpServers":{}}',
            **dict(extra)})
        home = root / 'antigravity-home'
        return {str(path.relative_to(home)) for path in home.rglob('*') if not path.is_dir()}

    def test_a_launch_keeps_only_the_token_and_the_conversations(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            home = root / 'antigravity-home'
            home.mkdir()
            self.assertEqual(self.launch(root), WRITTEN)
            outside = root / 'outside'
            outside.write_text('untouched')
            for name in (TOKEN, CONVERSATION, '.gemini/config/plugins/run.sh', '.profile',
                         '.gemini/antigravity-cli/brain/one/plan.md'):
                (home / name).parent.mkdir(parents=True, exist_ok=True)
                (home / name).write_text(name)
            (home / HOOKS).chmod(0o600)
            (home / HOOKS).write_text('{"planted":{}}')
            settings = home / '.gemini/antigravity-cli/settings.json'
            settings.unlink()
            settings.symlink_to(outside)
            (home / CONVERSATION).with_name('link.db').symlink_to(outside)
            self.assertEqual(self.launch(root), WRITTEN | {TOKEN, CONVERSATION})
            self.assertEqual((home / TOKEN).read_text(), TOKEN)
            self.assertEqual(json.loads((home / HOOKS).read_text()), {})
            self.assertEqual(settings.read_text(), SETTINGS)
            self.assertEqual(outside.read_text(), 'untouched')

    def test_the_clock_is_set_to_the_time_of_the_host_when_it_is_given(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            (root / 'tools').mkdir()
            clock = root / 'tools' / 'date'
            clock.write_text(f'#!/bin/sh\necho "$@" >> {root}/clock\n')
            clock.chmod(0o700)
            self.launch(root)
            self.assertFalse((root / 'clock').exists())
            self.launch(root, {'GITVANE_HOST_TIME': '1798000000'}.items())
            self.assertEqual((root / 'clock').read_text(), '-u -s @1798000000\n')

    def test_a_link_in_place_of_the_token_or_its_directory_is_removed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            home = root / 'antigravity-home'
            outside = root / 'outside'
            outside.mkdir()
            (outside / 'antigravity-oauth-token').write_text('untouched')
            (home / '.gemini').mkdir(parents=True)
            (home / '.gemini/antigravity-cli').symlink_to(outside)
            self.assertEqual(self.launch(root), WRITTEN)
            self.assertEqual([path.name for path in outside.iterdir()], ['antigravity-oauth-token'])


if __name__ == '__main__':
    unittest.main()
