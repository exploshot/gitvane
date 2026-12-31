import subprocess
import tempfile
import unittest
from pathlib import Path


IMAGE = Path(__file__).resolve().parents[3] / 'nix' / 'agent-guest-image.nix'
STUBS = 'mount() { :; }\nchown() { :; }\n'
SETFATTR = '#!/bin/sh\nprintf "%s\\n" "$*" >> "$MARKS"\n'


def mount_script(root):
    text = IMAGE.read_text(encoding='utf-8')
    script = text.split('writeScript "gitvane-workspace-mount" \'\'\n', 1)[1].split("\n  '';", 1)[0]
    script = script.split('export PATH=${busybox}/bin\n', 1)[1]
    for name in ('/scratch', '/worktree', '/run/gitvane'):
        script = script.replace(name, f'{root}{name}')
    script = script.replace('${toString previewUid}:${toString previewGid}', 'preview')
    return 'set -eu\n' + STUBS + script


class WorkspaceMountTests(unittest.TestCase):
    def test_a_restored_state_hides_nothing_this_revision_ships(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            tree, upper = root / 'worktree', root / 'scratch/preview-upper'
            for path in ('src/main.py', 'plain'):
                (tree / path).parent.mkdir(parents=True, exist_ok=True)
                (tree / path).write_text('new')
            for path in ('src/main.py', 'plain/old.py', 'data/kept.db'):
                (upper / path).parent.mkdir(parents=True, exist_ok=True)
                (upper / path).write_text('old')
            tools, marks = root / 'tools', root / 'marks'
            tools.mkdir()
            (tools / 'setfattr').write_text(SETFATTR)
            (tools / 'setfattr').chmod(0o755)
            subprocess.run(['/bin/sh', '-c', mount_script(root)], check=True,
                           env={'PATH': f'{tools}:/usr/bin:/bin', 'MARKS': str(marks)})
            self.assertFalse((upper / 'src/main.py').exists())
            self.assertFalse((upper / 'plain').exists())
            self.assertTrue((upper / 'data/kept.db').is_file())
            self.assertEqual(sorted(marks.read_text().splitlines()), [
                '-n trusted.overlay.opaque -v n .', '-n trusted.overlay.opaque -v n ./src'])


if __name__ == '__main__':
    unittest.main()
