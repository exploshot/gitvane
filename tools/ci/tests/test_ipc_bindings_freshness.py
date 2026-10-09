import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / "tools/ci/ipc_bindings_freshness.py"


def freshness_module():
    specification = importlib.util.spec_from_file_location("ipc_bindings_freshness", SCRIPT)
    module = importlib.util.module_from_spec(specification)
    specification.loader.exec_module(module)
    return module


class IpcBindingsFreshnessTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.command = self.root / "src-tauri/src/lib.rs"
        self.dto = self.root / "crates/shared-types/src/lib.rs"
        self.bindings = self.root / "src/types/generated/bindings.ts"
        for path in (self.command, self.dto, self.bindings):
            path.parent.mkdir(parents=True, exist_ok=True)
        self.command.write_text("specta command one")
        self.dto.write_text("specta DTO one")
        self.bindings.write_text("generated binding one")
        self.freshness = freshness_module()

    def test_stamp_detects_registered_command_and_dto_changes(self):
        sources = self.freshness.contract_sources(self.root)
        self.assertGreater(len(sources), 0)
        self.assertIn(self.command, sources)
        self.assertIn(self.dto, sources)
        self.freshness.stamp(self.root)
        self.assertTrue(self.freshness.check(self.root))
        self.command.write_text("specta command two")
        self.assertFalse(self.freshness.check(self.root))
        self.command.write_text("specta command one")
        self.dto.write_text("specta DTO two")
        self.assertFalse(self.freshness.check(self.root))

    def test_stamp_detects_missing_or_changed_generated_bindings(self):
        self.assertRaises(FileNotFoundError, self.freshness.check, self.root)
        self.freshness.stamp(self.root)
        self.bindings.write_text("generated binding two")
        self.assertFalse(self.freshness.check(self.root))
        self.bindings.unlink()
        self.assertFalse(self.freshness.check(self.root))
        self.bindings.write_text("generated binding one")
        (self.bindings.parent / self.freshness.STAMP_NAME).write_text("[]")
        self.assertFalse(self.freshness.check(self.root))

    def test_dev_check_names_recovery_command_when_stamp_is_missing(self):
        completed = subprocess.run(
            [sys.executable, str(SCRIPT), "check", "--root", str(self.root)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(completed.returncode, 1)
        self.assertIn("make generate-types", completed.stderr)
        self.freshness.stamp(self.root)
        completed = subprocess.run(
            [sys.executable, str(SCRIPT), "check", "--root", str(self.root)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(completed.returncode, 0)


if __name__ == "__main__":
    unittest.main()
