import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

from make_fixture import initialize_fixture_repository, install_dagger_fixture

INPUTS = (
    'Makefile',
    'nix/**',
    'tools/ci/gate.py',
    'tools/ci/read_dagger_var.py',
)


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
        initialize_fixture_repository(directory)
        shutil.copyfile(MAKEFILE, directory / 'Makefile')
        gate = directory / 'tools/ci/gate.py'
        gate.parent.mkdir(parents=True)
        shutil.copyfile(ROOT / 'tools/ci/gate.py', gate)
        shutil.copyfile(ROOT / 'tools/ci/read_dagger_var.py', gate.with_name('read_dagger_var.py'))
        binary = directory / 'bin'
        binary.mkdir()
        nix = binary / 'nix'
        nix.write_text('#!/bin/sh\ntest "$1" = develop && test "$2" = --command || exit 99\nshift 2\nexec "$@"\n')
        nix.chmod(0o700)
        destination = directory / filename
        destination.parent.mkdir(parents=True, exist_ok=True)
        original = f"existing lockfile: {filename}\n"
        destination.write_text(original)
        exporter = directory / "exporter"
        exporter.write_text(EXPORTER)
        exporter.chmod(0o700)
        install_dagger_fixture(binary, exporter)
        result = subprocess.run(
            ["make", target, "DAGGER_ENGINE=fixture"],
            cwd=directory,
            env={**os.environ, "EXPORT_MODE": mode, "VALIDATED_LOCKFILE": original + "\n",
                 "PATH": str(binary) + os.pathsep + os.environ['PATH']},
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


if __name__ == "__main__":
    unittest.main()
