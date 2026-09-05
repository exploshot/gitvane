import ast
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
MAKEFILE = ROOT / "Makefile"
EXPORTER = '''#!/usr/bin/env python3
import os
from pathlib import Path
import sys

output = Path(next(arg.split("=", 1)[1] for arg in sys.argv if arg.startswith("--path=")))
mode = os.environ["EXPORT_MODE"]
if mode == "failed":
    output.write_text("partial output")
    sys.exit(1)
if mode == "missing":
    output.unlink()
elif mode == "empty":
    output.write_text("")
elif mode == "valid":
    output.write_text(os.environ["VALIDATED_LOCKFILE"])
else:
    sys.exit("unexpected export mode")
'''


class LockfileExports(unittest.TestCase):
    def setUp(self):
        self.targets = re.findall(
            r"^(generate-[\w-]*lockfile):\n\t\$\(call export-lockfile,([^,]+),([^\)]+)\)",
            MAKEFILE.read_text(),
            re.MULTILINE,
        )
        declared = re.findall(r"^generate-[\w-]*lockfile:", MAKEFILE.read_text(), re.MULTILINE)
        self.assertGreater(len(declared), 0)
        self.assertEqual(len(self.targets), len(declared))

    def run_target(self, target, filename, mode):
        temporary = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(temporary.cleanup)
        directory = Path(temporary.name)
        destination = directory / filename
        destination.parent.mkdir(parents=True, exist_ok=True)
        original = f"existing lockfile: {filename}\n"
        destination.write_text(original)
        exporter = directory / "exporter"
        exporter.write_text(EXPORTER)
        exporter.chmod(0o700)
        result = subprocess.run(
            ["make", "-f", str(MAKEFILE), target, f"DAGGER_RUN={exporter}",
             "GATE_LOCK=unused", "GATE_RAW_LOG=unused"],
            cwd=directory,
            env={**os.environ, "EXPORT_MODE": mode, "VALIDATED_LOCKFILE": original + "\n"},
            capture_output=True,
            text=True,
        )
        return result, destination, original, directory

    def test_failed_or_missing_exports_preserve_existing_lockfile(self):
        for target, filename, _ in self.targets:
            for mode in ("failed", "missing", "empty"):
                with self.subTest(target=target, mode=mode):
                    result, destination, original, directory = self.run_target(target, filename, mode)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(filename, result.stderr)
                    self.assertEqual(destination.read_text(), original)
                    self.assertGreater(len(list(destination.parent.iterdir())), 0)
                    self.assertEqual(list(destination.parent.glob(f".{destination.name}.*")), [])

    def test_validated_export_replaces_existing_lockfile(self):
        for target, filename, _ in self.targets:
            with self.subTest(target=target):
                result, destination, original, directory = self.run_target(target, filename, "valid")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(destination.read_text(), original + "\n")
                self.assertGreater(len(list(destination.parent.iterdir())), 0)
                self.assertEqual(list(destination.parent.glob(f".{destination.name}.*")), [])


class SourceFilters(unittest.TestCase):
    def read_array(self, path, pattern):
        matches = re.findall(pattern, path.read_text())
        self.assertGreater(len(matches), 0)
        self.assertEqual(len(matches), 1)
        values = ast.literal_eval(matches[0])
        self.assertIsInstance(values, list)
        self.assertGreater(len(values), 0)
        return values

    def test_claude_worktrees_are_excluded_from_source(self):
        ignores = self.read_array(
            ROOT / "ci/src/index.ts", r"const SOURCE_IGNORE = (\[[^\]]*\])"
        )
        self.assertEqual(len(ignores), 13)
        self.assertIn(".claude/worktrees", ignores)
        self.assertIn(".claude/worktrees/**", ignores)

    def test_claude_is_excluded_from_eslint_and_its_mount(self):
        ignores = self.read_array(
            ROOT / "eslint.config.js", r"ignores:\s*(\[[^\]]*\])"
        )
        self.assertEqual(len(ignores), 7)
        self.assertIn(".claude/**", ignores)
        mounted_ignores = self.read_array(
            ROOT / "ci/src/index.ts", r"const ESLINT_SOURCE_IGNORE = (\[[^\]]*\])"
        )
        self.assertEqual(len(mounted_ignores), len(ignores))
        self.assertEqual(sorted(mounted_ignores), sorted(ignores))


if __name__ == "__main__":
    unittest.main()
