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
        self.assertEqual(len(matches), 1)
        values = ast.literal_eval(matches[0])
        self.assertGreater(len(values), 0)
        return values

    def test_youtrack_mount_covers_hooks_without_unrelated_claude_files(self):
        includes = self.read_array(
            ROOT / "ci/src/index.ts", r"const YOUTRACK_SOURCE = (\[[^\]]*\])"
        )
        claude_files = {
            path.relative_to(ROOT) for path in (ROOT / ".claude").rglob("*")
            if path.is_file()
        }
        required_hooks = {
            Path(".claude/hooks/guard-yt.py"),
            Path(".claude/hooks/session-start.sh"),
        }
        self.assertTrue(required_hooks <= claude_files)
        self.assertGreater(len(claude_files), len(required_hooks))
        mounted = {
            path for path in claude_files
            if any(path.match(pattern) for pattern in includes)
        }
        self.assertEqual(mounted, required_hooks)
        youtrack_files = {
            path.relative_to(ROOT)
            for path in (ROOT / "tools/youtrack").rglob("*") if path.is_file()
        }
        self.assertGreater(len(youtrack_files), 0)
        self.assertIn("tools/youtrack/**", includes)


if __name__ == "__main__":
    unittest.main()
