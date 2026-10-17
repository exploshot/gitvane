import importlib.util
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / "tools" / "ci" / "ipc_bindings_contract.py"
FLOW_COMMANDS = (
    "listFlows", "listFlowExecutions", "getFlowExecution", "getFlowExecutionForRun",
    "startFlowExecution", "approveFlowExecution", "rejectFlowExecution",
    "stopFlowExecution", "getFlow", "createFlow", "duplicateFlow", "archiveFlow",
    "restoreFlow", "saveFlowDraft", "saveFlowVersion", "importFlowYaml",
    "exportFlowYaml", "validateFlow", "parseFlowYaml", "renderFlowYaml",
    "simulateFlow",
)
CREATE_STACK_COMMAND = "createStack"
UPDATE_STACK_COMMAND = "updateStack"
NEW_COMMANDS = (
    "revokePreviewAuthorization",
    "adoptStackCandidate",
    "getMessageInsights",
    "getHistorySize",
    "getAgentRunStats",
    "mapLinkedProviderRepository",
    "reconcileReviewDraftSubmission",
    "getRebaseAvailability",
    "getRepositoryCoupling",
    "getFileHotspots",
    "getGraphDateMap",
    "getGraphDateSelection",
    "getGraphHeatRange",
    "searchHistory",
    "inspectContextTarget",
    "getFileHistory",
    "getFileBlame",
    "getChangelog",
    "captureFeedbackView",
    "getFeedbackLogPreview",
    "validateFeedbackImage",
)
EXISTING_POOL_HISTORY_COMMANDS = (
    "getPoolHistoryRetention",
    "setPoolHistoryRetention",
)
BRANCH_COMMANDS = (
    "inspectContextTarget",
    "getFileHistory",
    "getFileBlame",
    "getCommitIndexStatus",
    "getFileHotspots",
    "getOwnershipGaps",
)
MIN_BINDINGS_BYTES = 100_000
BASELINE_COMMIT = "a" * 40
REBASELINE_TICKET = "NGG-323"
MIN_LINK_COMMAND_BODY_TOKENS = 20


def contract_module():
    specification = importlib.util.spec_from_file_location("ipc_bindings_contract", SCRIPT)
    module = importlib.util.module_from_spec(specification)
    specification.loader.exec_module(module)
    return module


COMMAND_COUNT = len(contract_module().registered_command_names())


def rendered(names, size):
    invocations = "\n".join(f'TAURI_INVOKE("{name}")' for name in names).encode("ascii")
    return invocations + b"x" * max(0, size - len(invocations))


def default_names(count=COMMAND_COUNT):
    return [f"command_{index:03}" for index in range(count)]


class IpcBindingsContractTests(unittest.TestCase):
    def test_registered_command_parser_handles_paths_comments_and_trailing_comma(self):
        source = '''
const IGNORED: &str = "tauri_specta::collect_commands![fake::command]";
// tauri_specta::collect_commands![fake::command]
tauri_specta::collect_commands![
    ipc::nested::first,
    /* outer /* nested */ comment */ second::third,
    ::absolute::r#type,
    nested::r#match,
]
'''
        self.assertEqual(
            contract_module().registered_commands(source),
            ["first", "third", "type", "match"],
        )

    def test_registered_command_parser_detects_raw_identifier_duplicates(self):
        source = "tauri_specta::collect_commands![one::r#shared, two::shared,]"
        with self.assertRaisesRegex(Exception, "duplicate commands"):
            contract_module().registered_commands(source)

    def test_registered_command_parser_refuses_incomplete_absolute_path(self):
        with self.assertRaisesRegex(Exception, "invalid collect_commands path segment"):
            contract_module().registered_commands("tauri_specta::collect_commands![::]")

    def test_registered_command_parser_refuses_empty_macro(self):
        with self.assertRaisesRegex(Exception, "no commands"):
            contract_module().registered_commands("tauri_specta::collect_commands![]")
        with self.assertRaisesRegex(Exception, "found 0"):
            contract_module().registered_commands("fn no_registration() {}")

    def test_registered_command_parser_refuses_duplicate_names(self):
        source = "tauri_specta::collect_commands![one::shared, two::shared,]"
        with self.assertRaisesRegex(Exception, "duplicate commands"):
            contract_module().registered_commands(source)

    def test_registered_command_parser_refuses_unbalanced_macro(self):
        sources = (
            "tauri_specta::collect_commands![one::first,",
            "tauri_specta::collect_commands![one::first, (two::second]",
        )
        self.assertGreaterEqual(len(sources), 2)
        for source in sources:
            with self.subTest(source=source):
                with self.assertRaisesRegex(Exception, "unbalanced"):
                    contract_module().registered_commands(source)

    def test_recorded_commands_match_registered_signature_fixture(self):
        registered = contract_module().registered_command_names()
        self.assertGreaterEqual(len(registered), 300)
        self.assertEqual(len(registered), len(set(registered)))
        contract = json.loads(
            (ROOT / "tools/ci/contracts/ipc-bindings-v1.json").read_text()
        )
        self.assertGreaterEqual(len(contract["commands"]), 300)
        self.assertEqual(contract["commandCount"], len(registered))
        self.assertEqual(contract["commands"], registered)
        guest_commands = (
            "get_guest_layer_status", "fetch_guest_layer",
            "remove_guest_layer", "prune_guest_layers",
        )
        expected_prefix = ("get_host_platform", *guest_commands)
        self.assertEqual(
            tuple(contract["commands"][:len(expected_prefix)]),
            expected_prefix,
        )
        self.assertIn("list_provider_issues", contract["commands"])
        signatures = (
            ROOT / "src-tauri/tests/fixtures/ipc_command_signatures.txt"
        ).read_text().splitlines()
        guest_signatures = (
            "async getGuestLayerStatus(job: JobId) : Promise<Result<GuestLayerStatus[], IpcError>> {",
            "async fetchGuestLayer(name: string, job: JobId) : Promise<Result<GuestLayerStatus, IpcError>> {",
            "async removeGuestLayer(name: string | null, job: JobId) : Promise<Result<number, IpcError>> {",
            "async pruneGuestLayers(job: JobId) : Promise<Result<number, IpcError>> {",
        )
        expected_signature_prefix = (
            "async getHostPlatform() : Promise<Result<HostPlatform, IpcError>> {",
            *guest_signatures,
        )
        self.assertEqual(
            tuple(signatures[:len(expected_signature_prefix)]),
            expected_signature_prefix,
        )
        self.assertIn(
            "async listOpenIssueTrackerIssues(repoPath: string, connectionId: string, projectKey: string, offset: number) : Promise<Result<TrackerIssueListOutcome, IpcError>> {",
            signatures,
        )
        names = []
        for signature in signatures:
            match = re.fullmatch(r"async ([A-Za-z][A-Za-z0-9]*)\(.*", signature)
            self.assertIsNotNone(match, signature)
            names.append(match.group(1))
        expected = [
            parts[0] + "".join(part.title() for part in parts[1:])
            for command in registered
            for parts in [command.split("_")]
        ]
        self.assertGreaterEqual(len(registered), 300)
        self.assertGreaterEqual(len(names), 300)
        self.assertEqual(len(names), len(registered))
        self.assertEqual(len(expected), len(registered))
        flow_start = names.index(FLOW_COMMANDS[0])
        self.assertEqual(names[flow_start:flow_start + len(FLOW_COMMANDS)], list(FLOW_COMMANDS))
        self.assertEqual(
            expected.index("readPreviewConfigurationSource"),
            expected.index("savePreviewProposal") + 1,
        )
        self.assertEqual(
            expected.index("approvePreviewConfiguration"),
            expected.index("revokePreviewAuthorization") + 1,
        )
        required = set(
            NEW_COMMANDS
            + EXISTING_POOL_HISTORY_COMMANDS
            + BRANCH_COMMANDS
            + (
                "getRepositoryPrInsights",
                "getRepositoryActivity",
                "getCiInsights",
                "searchHistory",
            )
        )
        self.assertGreaterEqual(len(required), len(NEW_COMMANDS))
        self.assertEqual(names[flow_start:flow_start + len(FLOW_COMMANDS)], list(FLOW_COMMANDS))
        for name in required:
            self.assertEqual(names.count(name), 1)
        self.assertEqual(names.count("listOpenIssueTrackerIssues"), 1)
        self.assertEqual(names.count(CREATE_STACK_COMMAND), 1)
        self.assertEqual(names.index(CREATE_STACK_COMMAND) + 1, names.index(UPDATE_STACK_COMMAND))
        self.assertEqual(names, expected)

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.directory = Path(self.temporary.name)
        self.bindings = self.directory / "bindings.ts"
        self.baseline_bindings = self.directory / "baseline-bindings.ts"
        self.contract = self.directory / "contract.json"

    def tearDown(self):
        self.temporary.cleanup()

    def artifact(self, names=None, size=MIN_BINDINGS_BYTES):
        selected = names if names is not None else default_names()
        self.bindings.write_bytes(rendered(selected, size))

    def baseline(self, names=None, size=MIN_BINDINGS_BYTES):
        selected = names if names is not None else default_names()
        self.baseline_bindings.write_bytes(rendered(selected, size))

    def run_script(self, *arguments):
        return subprocess.run(
            [sys.executable, str(SCRIPT), *arguments],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )

    def capture(self, ticket="", baseline_commit=BASELINE_COMMIT):
        if not self.baseline_bindings.exists() and self.bindings.exists():
            self.baseline_bindings.write_bytes(self.bindings.read_bytes())
        arguments = [
            "capture",
            "--bindings",
            str(self.bindings),
            "--baseline-bindings",
            str(self.baseline_bindings),
            "--baseline-commit",
            baseline_commit,
            "--output",
            str(self.contract),
        ]
        if ticket:
            arguments.extend(["--rebaseline-ticket", ticket])
        return self.run_script(*arguments)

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
        self.assertIn(f"{COMMAND_COUNT - 1} commands; expected {COMMAND_COUNT}", result.stderr)

    def test_historical_197_command_population_is_refused(self):
        self.artifact([f"command_{index:03}" for index in range(197)])
        result = self.capture()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"197 commands; expected {COMMAND_COUNT}", result.stderr)

    def test_abbreviated_baseline_commit_is_refused(self):
        self.artifact()
        result = self.capture(baseline_commit="6b666748")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("metadata must be a full lowercase commit SHA", result.stderr)

    def test_tool_and_test_command_population_agree(self):
        module = contract_module()
        self.assertGreaterEqual(COMMAND_COUNT, 300)
        self.assertEqual(len(module.registered_command_names()), COMMAND_COUNT)
        self.assertEqual(module.MIN_BINDINGS_BYTES, MIN_BINDINGS_BYTES)

    def test_count_checks_follow_registered_command_population(self):
        module = contract_module()
        names = default_names()
        registration = self.directory / "lib.rs"
        registration.write_text(
            "fn fixture() { let _ = tauri_specta::collect_commands!["
            + ",".join(names)
            + ",]; }"
        )
        self.artifact(names)
        with patch.object(module, "REGISTRATION_PATH", registration):
            facts = module.binding_facts(self.bindings)
            self.assertEqual(facts["commandCount"], COMMAND_COUNT)
            self.assertEqual(facts["commands"], names)
            self.contract.write_text(
                json.dumps(
                    {"version": 1, "baselineCommit": BASELINE_COMMIT, **facts}
                )
            )
            self.assertEqual(module.manifest(self.contract), json.loads(self.contract.read_text()))
            self.artifact(names[:-1])
            with self.assertRaisesRegex(
                module.ContractError,
                f"{COMMAND_COUNT - 1} commands; expected {COMMAND_COUNT}",
            ):
                module.binding_facts(self.bindings)

    def test_strict_capture_refuses_baseline_drift(self):
        self.artifact()
        self.baseline(default_names(), size=MIN_BINDINGS_BYTES + 1)
        result = self.capture()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("differ from the baseline", result.stderr)
        self.assertIn("byteLength", result.stderr)
        self.assertIn("IPC_REBASELINE_TICKET", result.stderr)
        self.assertFalse(self.contract.exists())

    def test_rebaseline_records_the_declared_change_and_its_inventory_delta(self):
        baseline_names = default_names()
        changed_names = baseline_names[:-1] + ["command_replacement"]
        self.baseline(baseline_names)
        self.artifact(changed_names)
        head_commit = "b" * 40
        result = self.capture(ticket=REBASELINE_TICKET, baseline_commit=head_commit)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"rebaseline {REBASELINE_TICKET}", result.stdout)
        added = [name for name in changed_names if name not in baseline_names]
        removed = [name for name in baseline_names if name not in changed_names]
        self.assertGreaterEqual(len(added), 1)
        self.assertGreaterEqual(len(removed), 1)
        for name in added + removed:
            self.assertIn(name, result.stdout)
        value = json.loads(self.contract.read_text())
        self.assertEqual(value["baselineCommit"], head_commit)
        self.assertEqual(value["commands"], changed_names)
        self.assertEqual(self.check().returncode, 0)

    def test_rebaseline_refuses_an_undeclared_no_op(self):
        self.artifact()
        result = self.capture(ticket=REBASELINE_TICKET)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("identical to the baseline", result.stderr)
        self.assertFalse(self.contract.exists())

    def test_rebaseline_ticket_must_name_an_issue(self):
        self.artifact()
        self.baseline(default_names(), size=MIN_BINDINGS_BYTES + 1)
        rejected = ["yes", "true", "NGG", "NGG-", "NGG-0", "ngg-323", "NGG-323 "]
        self.assertGreaterEqual(len(rejected), 1)
        for ticket in rejected:
            with self.subTest(ticket=ticket):
                result = self.capture(ticket=ticket)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("must name a YouTrack issue", result.stderr)
                self.assertFalse(self.contract.exists())

    def test_rebaseline_still_enforces_the_command_inventory(self):
        self.baseline()
        self.artifact(default_names(COMMAND_COUNT + 1))
        result = self.capture(ticket=REBASELINE_TICKET)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"{COMMAND_COUNT + 1} commands; expected {COMMAND_COUNT}", result.stderr)
        self.assertFalse(self.contract.exists())

    def test_missing_baseline_bindings_are_refused(self):
        self.artifact()
        self.baseline_bindings.write_bytes(b"")
        result = self.capture()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("baseline bindings", result.stderr)
        self.assertIn("empty", result.stderr)

    def test_missing_contract_is_refused(self):
        self.artifact()
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("binding contract is missing", result.stderr)

    def test_malformed_and_unknown_manifest_fields_are_refused(self):
        self.artifact()
        self.assertEqual(self.capture().returncode, 0)
        valid = json.loads(self.contract.read_text())
        fields = contract_module().MANIFEST_FIELDS
        self.assertGreaterEqual(len(fields), 1)
        self.assertEqual(set(valid), set(fields))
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
        self.assertIn(f"commandCount must be {COMMAND_COUNT}", result.stderr)

    def test_wrong_length_digest_and_inventory_are_refused(self):
        self.artifact()
        self.assertEqual(self.capture().returncode, 0)
        original = json.loads(self.contract.read_text())
        changes = [
            ({"byteLength": original["byteLength"] + 1}, "byteLength"),
            ({"sha256": "0" * 64}, "sha256"),
            ({"commands": list(reversed(original["commands"]))}, "commands"),
        ]
        compared = contract_module().COMPARED_FIELDS
        self.assertGreaterEqual(len(compared), 1)
        self.assertEqual({field for _, field in changes} | {"commandCount"}, set(compared))
        for change, field in changes:
            with self.subTest(field=field):
                value = dict(original)
                value.update(change)
                self.contract.write_text(json.dumps(value))
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(field, result.stderr)

    def test_capture_uses_protected_watchdog(self):
        source = (ROOT / 'Makefile').read_text()
        self.assertIn('override WATCH_DAGGER_CALL :=', source)
        capture = source.split('\ncapture-ipc-bindings-contract:\n', 1)[1].split('\ndefine export-lockfile', 1)[0]
        self.assertEqual(capture.count('$(WATCH_DAGGER_CALL)'), 2)
