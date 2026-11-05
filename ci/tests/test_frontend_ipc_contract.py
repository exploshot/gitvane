import ast
import fnmatch
import importlib.util
import json
from pathlib import Path
import re
import unittest

from ci.tests import ts_source


ROOT = Path(__file__).resolve().parents[2]
ERROR_CODE_FLOOR = 300
COMMAND_FLOOR = 400
ERROR_SOURCE = ROOT / 'src-tauri/src/error.rs'
REGISTRATION_SOURCE = ROOT / 'src-tauri/src/lib.rs'
FRONTEND_ERROR_SOURCE = ROOT / 'src/composables/useWorktrees.ts'
HARNESS_SOURCE = ROOT / 'src/tests/harness/ipcHarness.ts'
QA_SOURCE = ROOT / 'qa/ipc-mock.ts'
QA_SPEC_SOURCE = ROOT / 'src/tests/qaIpcMock.spec.ts'


def load_tool(name):
    specification = importlib.util.spec_from_file_location(
        name, ROOT / 'tools/ci' / f'{name}.py')
    module = importlib.util.module_from_spec(specification)
    specification.loader.exec_module(module)
    return module


CONTRACT = load_tool('ipc_bindings_contract')
TYPESCRIPT = load_tool('typescript_tokens')


def marker_end(tokens, marker):
    matches = [index + len(marker) for index in range(len(tokens))
               if tokens[index:index + len(marker)] == marker]
    if len(matches) != 1:
        raise ValueError(f'expected one {marker}; found {len(matches)}')
    return matches[0]


def entries(tokens, marker):
    start = marker_end(tokens, marker)
    stack = [marker[-1]]
    parts = []
    for index in range(start, len(tokens)):
        token = tokens[index]
        if token in TYPESCRIPT.OPENING:
            stack.append(token)
        elif token in TYPESCRIPT.CLOSING:
            if stack.pop() != TYPESCRIPT.CLOSING[token]:
                raise ValueError(f'unbalanced {marker}')
            if not stack:
                if index > start:
                    parts.append(tokens[start:index])
                return parts
        elif token == ',' and len(stack) == 1:
            parts.append(tokens[start:index])
            start = index + 1
    raise ValueError(f'unclosed {marker}')


def object_entries(source, marker):
    result = {}
    for entry in entries(TYPESCRIPT.tokenize(source)[0], marker):
        if len(entry) < 3 or entry[1] != ':' or not entry[0].isidentifier():
            raise ValueError(f'unsupported property: {entry}')
        if entry[0] in result:
            raise ValueError(f'duplicate property: {entry[0]}')
        result[entry[0]] = entry[2:]
    return result


def rust_error_codes(source):
    variants = entries(CONTRACT.rust_tokens(source, include_strings=True), [
        '#', '[', 'serde', '(', 'rename_all', '=', '"snake_case"', ')', ']',
        'pub', 'enum', 'IpcErrorCode', '{'])
    codes = []
    for variant in variants:
        if (len(variant) == 10 and variant[:6] == ['#', '[', 'serde', '(', 'rename', '=']
                and variant[7:9] == [')', ']'] and variant[9].isidentifier()):
            code = ast.literal_eval(variant[6])
            if not isinstance(code, str):
                raise ValueError(f'IPC error rename must be a string: {variant}')
            codes.append(code)
        elif len(variant) == 1 and variant[0].isidentifier():
            codes.append(re.sub(r'(?<!^)([A-Z])', r'_\1', variant[0]).lower())
        else:
            raise ValueError(f'unsupported IPC error variant: {variant}')
    return codes


def frontend_error_codes(source):
    values = entries(TYPESCRIPT.tokenize(source)[0], ['const', 'IPC_ERROR_CODES', '=', '['])
    aliases = TYPESCRIPT.tokenize((ROOT / 'src/constants/ipcContract.ts').read_text())[0]
    transient = object_entries(
        (ROOT / 'src/utils/transientErrors.ts').read_text(),
        ['const', 'TRANSIENT_ERROR_CODE', '=', '{'])
    codes = []
    for value in values:
        if len(value) == 1 and value[0].isidentifier():
            start = marker_end(aliases, ['const', value[0], '='])
            if aliases[start:start + 2] != ['TRANSIENT_ERROR_CODE', '.']:
                raise ValueError(f'unsupported error code alias: {value}')
            value = transient[aliases[start + 2]]
        if len(value) != 1:
            raise ValueError(f'unsupported error code: {value}')
        code = ast.literal_eval(value[0])
        if not isinstance(code, str):
            raise ValueError(f'error code must be a string: {value}')
        codes.append(code)
    return codes


def rust_commands(source):
    return [parts[0] + ''.join(part.title() for part in parts[1:])
            for name in CONTRACT.registered_commands(source)
            for parts in [name.split('_')]]


def fixture_commands(source):
    return list(object_entries(
        source, ['const', 'DEFAULT_FIXTURES', ':', 'CommandFixtures', '=', '{']))


def qa_fixture_commands(source):
    marker = TYPESCRIPT.tokenize(
        'const fixtures: Record<string, (args?: InvokeArgs) => unknown> = {')[0]
    return list(object_entries(source, marker))


def assert_coverage(test, expected, actual, floor):
    test.assertGreaterEqual(len(expected), floor)
    test.assertGreaterEqual(len(actual), floor)
    test.assertEqual(len(expected), len(set(expected)), 'duplicate Rust entries')
    test.assertEqual(len(actual), len(set(actual)), 'duplicate frontend entries')
    test.assertEqual(set(expected), set(actual))


class FrontendIpcContractTests(unittest.TestCase):
    def test_error_map_covers_every_rust_ipc_error_code(self):
        assert_coverage(self, rust_error_codes(ERROR_SOURCE.read_text()),
                        frontend_error_codes(FRONTEND_ERROR_SOURCE.read_text()), ERROR_CODE_FLOOR)

    def test_harness_covers_every_registered_command(self):
        assert_coverage(self, rust_commands(REGISTRATION_SOURCE.read_text()),
                        fixture_commands(HARNESS_SOURCE.read_text()), COMMAND_FLOOR)

    def test_qa_fixtures_cover_every_registered_command(self):
        assert_coverage(self, CONTRACT.registered_commands(REGISTRATION_SOURCE.read_text()),
                        qa_fixture_commands(QA_SOURCE.read_text()), COMMAND_FLOOR)

    def test_qa_spec_expects_the_registered_command_count(self):
        registered = CONTRACT.registered_commands(REGISTRATION_SOURCE.read_text())
        self.assertGreaterEqual(len(registered), COMMAND_FLOOR)
        tokens, lines = TYPESCRIPT.tokenize(QA_SPEC_SOURCE.read_text())
        start = marker_end(tokens, ['const', 'QA_REGISTERED_COMMAND_COUNT', '='])
        initializer = ''.join(token for token, line in zip(tokens[start:], lines[start:])
                              if line == lines[start]).removesuffix(';')
        self.assertEqual(initializer, str(len(registered)))

    def test_added_rust_error_without_frontend_coverage_fails(self):
        source = ERROR_SOURCE.read_text().replace(
            'pub enum IpcErrorCode {', 'pub enum IpcErrorCode {\nContractProbe,', 1)
        with self.assertRaisesRegex(AssertionError, 'contract_probe'):
            assert_coverage(self, rust_error_codes(source),
                            frontend_error_codes(FRONTEND_ERROR_SOURCE.read_text()), ERROR_CODE_FLOOR)

    def test_added_registered_command_without_fixture_fails(self):
        source = REGISTRATION_SOURCE.read_text().replace(
            'tauri_specta::collect_commands![',
            'tauri_specta::collect_commands![contract_probe,', 1)
        with self.assertRaisesRegex(AssertionError, 'contractProbe'):
            assert_coverage(self, rust_commands(source),
                            fixture_commands(HARNESS_SOURCE.read_text()), COMMAND_FLOOR)
        with self.assertRaisesRegex(AssertionError, 'contract_probe'):
            assert_coverage(self, CONTRACT.registered_commands(source),
                            qa_fixture_commands(QA_SOURCE.read_text()), COMMAND_FLOOR)

    def test_empty_populations_fail(self):
        with self.assertRaises(AssertionError):
            assert_coverage(self, [], [], ERROR_CODE_FLOOR)
        with self.assertRaises(AssertionError):
            assert_coverage(self, [], [], COMMAND_FLOOR)

    def test_removed_and_duplicate_frontend_error_codes_fail(self):
        expected = rust_error_codes(ERROR_SOURCE.read_text())
        source = FRONTEND_ERROR_SOURCE.read_text()
        removed = source.replace("  'programme_rejected',\n", '', 1)
        with self.assertRaisesRegex(AssertionError, 'programme_rejected'):
            assert_coverage(self, expected, frontend_error_codes(removed), ERROR_CODE_FLOOR)
        duplicated = source.replace("'programme_rejected',", "'programme_rejected', 'programme_rejected',", 1)
        with self.assertRaisesRegex(AssertionError, 'duplicate frontend'):
            assert_coverage(self, expected, frontend_error_codes(duplicated), ERROR_CODE_FLOOR)

    def test_removed_fixture_fails(self):
        source = HARNESS_SOURCE.read_text().replace(
            "  programmeShow: notFixtured('programmeShow'),\n", '', 1)
        with self.assertRaisesRegex(AssertionError, 'programmeShow'):
            assert_coverage(self, rust_commands(REGISTRATION_SOURCE.read_text()),
                            fixture_commands(source), COMMAND_FLOOR)

    def test_removed_qa_fixture_fails(self):
        expected = CONTRACT.registered_commands(REGISTRATION_SOURCE.read_text())
        for command in ('programme_show', 'put_local_check_definition',
                        'list_local_check_definitions', 'remove_local_check_definition'):
            with self.subTest(command=command):
                source = QA_SOURCE.read_text().replace(
                    f'  {command}: unavailableQaCommand,\n', '', 1)
                with self.assertRaisesRegex(AssertionError, command):
                    assert_coverage(self, expected, qa_fixture_commands(source), COMMAND_FLOOR)

    def test_extra_qa_fixture_fails(self):
        source = QA_SOURCE.read_text().replace(
            '  programme_show:', '  contract_probe: unavailableQaCommand,\n  programme_show:', 1)
        with self.assertRaisesRegex(AssertionError, 'contract_probe'):
            assert_coverage(self, CONTRACT.registered_commands(REGISTRATION_SOURCE.read_text()),
                            qa_fixture_commands(source), COMMAND_FLOOR)

    def test_regex_array_tokens_preserve_following_declarations(self):
        source = '''const patterns = [/['"]/i, /[\\/]/]; const following = 'value' '''
        tokens = TYPESCRIPT.tokenize(source)[0]
        self.assertGreaterEqual(len(tokens), 10)
        self.assertEqual(entries(tokens, ['const', 'patterns', '=', '[']),
                         [[r'''/['"]/i'''], [r'/[\/]/']])
        self.assertEqual(tokens[-4:], ['const', 'following', '=', "'value'"])

    def test_ci_lane_mounts_contract_sources(self):
        tokens = TYPESCRIPT.tokenize((ROOT / 'ci/src/index.ts').read_text())[0]
        includes = [ast.literal_eval(entry[0]) for entry in
                    entries(tokens, ['const', 'CI_TEST_SOURCE', '=', '['])]
        self.assertGreaterEqual(len(includes), 10)
        paths = (
            ERROR_SOURCE, REGISTRATION_SOURCE, FRONTEND_ERROR_SOURCE, HARNESS_SOURCE,
            QA_SOURCE, QA_SPEC_SOURCE,
            ROOT / 'src/constants/ipcContract.ts', ROOT / 'src/utils/transientErrors.ts',
            ROOT / 'tools/ci/ipc_bindings_contract.py', ROOT / 'tools/ci/typescript_tokens.py',
            Path(__file__).resolve(), ROOT / 'ci/tests/ts_source.py',
        )
        for path in paths:
            relative = path.relative_to(ROOT).as_posix()
            self.assertTrue(path.is_file(), relative)
            self.assertTrue(any(fnmatch.fnmatchcase(relative, pattern) for pattern in includes), relative)

    def test_parsers_ignore_comments_strings_and_nested_fixture_properties(self):
        source = '''
const ignored = "const DEFAULT_FIXTURES: CommandFixtures = { fake: value }";
const DEFAULT_FIXTURES: CommandFixtures = {
  /* NGG-2181 */ first: vi.fn(async () => ({ nested: 'value,}', data: [1, 2] })),
  second: notFixtured('second'),
}
'''
        self.assertEqual(fixture_commands(source), ['first', 'second'])
        rust = '''
const IGNORED: &str = "enum IpcErrorCode { Fake }";
#[serde(rename_all = "snake_case")]
pub enum IpcErrorCode {
    First, /* NGG-2181 */ SecondCode,
    #[serde(rename = "microvm_refused")] MicroVmRefused,
}
'''
        self.assertEqual(rust_error_codes(rust), ['first', 'second_code', 'microvm_refused'])

    def test_duplicate_fixture_and_missing_inventory_fail(self):
        source = 'const DEFAULT_FIXTURES: CommandFixtures = { first: f(), first: g() }'
        with self.assertRaisesRegex(ValueError, 'duplicate property'):
            fixture_commands(source)
        with self.assertRaisesRegex(ValueError, 'found 0'):
            frontend_error_codes('export const unrelated = []')
        with self.assertRaisesRegex(ValueError, 'found 0'):
            rust_error_codes('enum Unrelated { Value }')
        qa = 'const fixtures: Record<string, (args?: InvokeArgs) => unknown> = { first: f, first: g }'
        with self.assertRaisesRegex(ValueError, 'duplicate property'):
            qa_fixture_commands(qa)
        with self.assertRaisesRegex(ValueError, 'found 0'):
            qa_fixture_commands('export const unrelated = {}')

    def test_gate_typechecks_fresh_bindings_and_discovers_contract_tests(self):
        source = (ROOT / 'ci/src/index.ts').read_text()
        lanes = ts_source.lane_names(ROOT)
        self.assertGreaterEqual(len(lanes), 10)
        self.assertIn('typecheck', lanes)
        self.assertIn('ciTests', lanes)
        runners = ts_source.lane_runners(ts_source.method_body(source, 'verify'))
        self.assertIn('this.typecheckBody(', runners['typecheck'])
        self.assertIn('this.ciTests(', runners['ciTests'])
        typecheck = ts_source.method_body(source, 'typecheck')
        self.assertIn('this.frontendContainer(', typecheck)
        self.assertIn(".withExec(['pnpm', 'typecheck'])", typecheck)
        for name, signature, required in (
            ('frontendContainer', 'source: Directory, cargoJobs: number): Container',
             'this.withGeneratedTypes('),
            ('withGeneratedTypes', 'container: Container, source: Directory, cargoJobs: number): Container',
             'withMountedDirectory(GENERATED_TYPES_PATH, this.generatedTypes(source, cargoJobs))'),
            ('generatedTypes', 'source: Directory, cargoJobs: number): Directory',
             'this.checkedGeneratedTypes(source, cargoJobs)'),
            ('checkedGeneratedTypes', 'source: Directory, cargoJobs: number): Container',
             'this.rawGeneratedTypes(source, cargoJobs)'),
            ('rawGeneratedTypes', 'source: Directory, cargoJobs: number): Container',
             "'--features', 'generate-types', '--bin', 'generate_types'"),
        ):
            body = ts_source.function_body(source, f'private {name}({signature} {{')
            self.assertIn(required, body)
        self.assertIn("discover('ci/tests')", ts_source.method_body(source, 'ciTests'))
        package = json.loads((ROOT / 'package.json').read_text())
        self.assertEqual(package['scripts']['typecheck'], 'vue-tsc --noEmit')
        config = json.loads((ROOT / 'tsconfig.json').read_text())
        self.assertIn('src/**/*.ts', config['include'])
