import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]

SPEC = importlib.util.spec_from_file_location('private_tooling_gate', ROOT / 'tools/ci/gate.py')
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class PrivateToolingTests(unittest.TestCase):
    def test_the_gate_accepts_a_tree_with_all_private_files_or_with_none(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            git = lambda *arguments: subprocess.run(['git', *arguments], cwd=root, check=True, capture_output=True)
            git('init', '--quiet')
            self.assertIsNone(gate.hook_index_check(root))
            for name in gate.PRIVATE_TOOLING:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(name)
            self.assertIn('not executable', gate.hook_index_check(root))
            (root / gate.PRIVATE_TOOLING[0]).chmod(0o755)
            self.assertIsNone(gate.hook_index_check(root))
            git('add', '--all')
            self.assertIsNone(gate.hook_index_check(root))
            for name in gate.PRIVATE_TOOLING:
                git('rm', '--cached', '--quiet', name)
                self.assertIn('incomplete', gate.hook_index_check(root))
                git('add', name)


if __name__ == '__main__':
    unittest.main()
