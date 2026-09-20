import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / "tools" / "ci" / "ipc_bindings_contract.py"
COMMAND_COUNT = 203
MIN_BINDINGS_BYTES = 100_000
BASELINE_COMMIT = "a" * 40


class IpcBindingsContractTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.directory = Path(self.temporary.name)
        self.bindings = self.directory / "bindings.ts"
        self.contract = self.directory / "contract.json"

    def tearDown(self):
        self.temporary.cleanup()

    def artifact(self, names=None, size=MIN_BINDINGS_BYTES):
        selected = names if names is not None else [f"command_{index:03}" for index in range(COMMAND_COUNT)]
        invocations = "\n".join(f'TAURI_INVOKE("{name}")' for name in selected).encode("ascii")
        padding = b"x" * max(0, size - len(invocations))
        self.bindings.write_bytes(invocations + padding)

    def run_script(self, *arguments):
        return subprocess.run(
            [sys.executable, str(SCRIPT), *arguments],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )

    def capture(self):
        return self.run_script(
            "capture",
            "--bindings",
            str(self.bindings),
            "--baseline-commit",
            BASELINE_COMMIT,
            "--output",
            str(self.contract),
        )

    def check(self):
        return self.run_script(
            "check",
            "--bindings",
            str(self.bindings),
            "--contract",
            str(self.contract),
        )

    def test_capture_and_check_preserve_exact_bytes_and_inventory(self):
        self.artifact()
        captured = self.capture()
        self.assertEqual(captured.returncode, 0, captured.stderr)
        value = json.loads(self.contract.read_text())
        self.assertEqual(value["version"], 1)
        self.assertEqual(value["baselineCommit"], BASELINE_COMMIT)
        self.assertEqual(value["commandCount"], COMMAND_COUNT)
        self.assertEqual(len(value["commands"]), COMMAND_COUNT)
        checked = self.check()
        self.assertEqual(checked.returncode, 0, checked.stderr)

        content = self.bindings.read_bytes()
        self.bindings.write_bytes(content[:-1] + bytes([content[-1] ^ 1]))
        mutated = self.check()
        self.assertNotEqual(mutated.returncode, 0)
        self.assertIn("sha256", mutated.stderr)

    def test_empty_generation_is_refused(self):
        self.bindings.write_bytes(b"")
        result = self.capture()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("empty", result.stderr)

    def test_short_generation_is_refused(self):
        self.artifact(size=MIN_BINDINGS_BYTES - 1)
        result = self.capture()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("expected at least", result.stderr)

    def test_duplicate_command_is_refused(self):
        names = [f"command_{index:03}" for index in range(COMMAND_COUNT - 1)]
        names.append(names[0])
        self.artifact(names)
        result = self.capture()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("duplicate commands", result.stderr)

    def test_wrong_generated_command_count_is_refused(self):
        self.artifact([f"command_{index:03}" for index in range(COMMAND_COUNT - 1)])
        result = self.capture()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("202 commands; expected 203", result.stderr)

    def test_historical_197_command_population_is_refused(self):
        self.artifact([f"command_{index:03}" for index in range(197)])
        result = self.capture()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("197 commands; expected 203", result.stderr)

    def test_abbreviated_baseline_commit_is_refused(self):
        self.artifact()
        result = self.run_script(
            "capture",
            "--bindings",
            str(self.bindings),
            "--baseline-commit",
            "6b666748",
            "--output",
            str(self.contract),
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("metadata must be a full lowercase commit SHA", result.stderr)

    def test_missing_contract_is_refused(self):
        self.artifact()
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("binding contract is missing", result.stderr)

    def test_malformed_and_unknown_manifest_fields_are_refused(self):
        self.artifact()
        self.assertEqual(self.capture().returncode, 0)
        valid = json.loads(self.contract.read_text())
        unknown = dict(valid)
        unknown["unknown"] = True
        for content, message in [
            ("{", "malformed"),
            (json.dumps(unknown), "fields differ"),
        ]:
            with self.subTest(message=message):
                self.contract.write_text(content)
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)

    def test_baseline_commit_is_review_metadata_during_check(self):
        self.artifact()
        self.assertEqual(self.capture().returncode, 0)
        value = json.loads(self.contract.read_text())
        value["baselineCommit"] = "b" * 40
        self.contract.write_text(json.dumps(value))
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_duplicate_manifest_field_is_refused(self):
        self.artifact()
        self.contract.write_text('{"version":1,"version":1}')
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("repeats field", result.stderr)

    def test_wrong_manifest_count_is_refused(self):
        self.artifact()
        self.assertEqual(self.capture().returncode, 0)
        value = json.loads(self.contract.read_text())
        value["commandCount"] = COMMAND_COUNT - 1
        self.contract.write_text(json.dumps(value))
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("commandCount must be 203", result.stderr)

    def test_wrong_length_digest_and_inventory_are_refused(self):
        self.artifact()
        self.assertEqual(self.capture().returncode, 0)
        original = json.loads(self.contract.read_text())
        changes = [
            ({"byteLength": original["byteLength"] + 1}, "byteLength"),
            ({"sha256": "0" * 64}, "sha256"),
            ({"commands": list(reversed(original["commands"]))}, "commands"),
        ]
        for change, field in changes:
            with self.subTest(field=field):
                value = dict(original)
                value.update(change)
                self.contract.write_text(json.dumps(value))
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(field, result.stderr)

    def test_capture_rejects_dagger_run_without_module_call_override(self):
        result = subprocess.run(
            [
                "make",
                "capture-ipc-bindings-contract",
                "DAGGER_RUN=true",
            ],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("DAGGER_RUN override requires a DAGGER_CALL override", result.stderr)
        self.assertNotIn("IPC_BASELINE_COMMIT is required", result.stderr)
