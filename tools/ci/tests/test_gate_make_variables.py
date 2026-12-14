import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[3]
GUARDED_GIT_SECONDS = 'GIT_SECONDS = 5'
LOADED_GIT_SECONDS = 'GIT_SECONDS = 120'
LOADED_PROBE_SECONDS = '120'
ALLOW_OVERRIDES = frozenset({
    'DAGGER_ENGINE', 'DAGGER_DOCKER_HOST', 'DAGGER_CACHE_SLOT', 'DOCKER_HOST',
    '_EXPERIMENTAL_DAGGER_RUNNER_HOST', 'GATE_SILENCE_SECONDS',
    'TE_GATE_LOCK_WAIT',
})
RECIPE_TARGETS = frozenset({'verify', 'verify-fast', 'gate-wrapped'})
LANE_VARIABLES = frozenset({'DAGGER_RUN', 'WATCH_DAGGER_CALL'})
ASSIGNMENT = re.compile(
    r'^(?:(override|export|private) )*([A-Za-z_.-][A-Za-z0-9_.-]*)\s*[:?+]?=\s*(.*)$')
TARGET_ASSIGNMENT = re.compile(r'^([^:#=]+):\s*(.*)$')
REFERENCE = re.compile(r'(?<!\$)\$\(([A-Za-z_.-][A-Za-z0-9_.-]*)\)')
CALL = re.compile(r'(?<!\$)\$\(call ([A-Za-z_.-][A-Za-z0-9_.-]*),')
CONDITIONAL = re.compile(r'^(?:ifeq|ifneq|ifdef|ifndef)\b')
INCLUDE = re.compile(r'^(?:include|-include|sinclude)\s+(.+)$')
SIMPLE_INCLUDE = re.compile(r'^[A-Za-z0-9_./-]+$')
GATED_INDIRECT_TARGETS = frozenset({
    'install-cli',
})


def references(value):
    found = set(REFERENCE.findall(value)) | set(CALL.findall(value))
    for name in ('ifdef', 'ifndef'):
        match = re.match(rf'^{name}\s+([A-Za-z_.-][A-Za-z0-9_.-]*)', value)
        if match:
            found.add(match.group(1))
    return found


def logical_lines(source):
    pending = ''
    for line in source.splitlines():
        pending += line
        if pending.endswith('\\'):
            pending = pending[:-1] + ' '
            continue
        yield pending
        pending = ''
    if pending:
        yield pending


def make_structure(path):
    assignments = {}
    recipes = {}

    def visit(file, inherited_guards, visiting):
        file = file.resolve()
        if file in visiting:
            raise AssertionError(f'cyclic Make include: {file}')
        guards = []
        target = None
        for line in logical_lines(file.read_text()):
            stripped = line.strip()
            if CONDITIONAL.match(stripped):
                guards.append(references(stripped))
                target = None
                continue
            if stripped.startswith('else'):
                if not guards:
                    raise AssertionError(f'unmatched Make else: {file}')
                guards[-1].update(references(stripped.removeprefix('else').strip()))
                target = None
                continue
            if stripped == 'endif':
                if not guards:
                    raise AssertionError(f'unmatched Make endif: {file}')
                guards.pop()
                target = None
                continue
            active = set(inherited_guards).union(*guards)
            included = INCLUDE.match(stripped)
            if included:
                expression = included.group(1)
                include_guards = active | references(expression)
                for name in REFERENCE.findall(expression):
                    definitions = assignments.get(name, [])
                    if len(definitions) != 1:
                        raise AssertionError(f'unresolved Make include: {name}')
                    expression = expression.replace(f'$({name})', definitions[0][1])
                for entry in expression.split():
                    if not SIMPLE_INCLUDE.fullmatch(entry):
                        raise AssertionError(f'unsupported Make include: {entry}')
                    included_file = file.parent / entry
                    if included_file.exists():
                        visit(included_file, include_guards, visiting | {file})
                    elif not stripped.startswith(('-include', 'sinclude')):
                        raise AssertionError(f'missing Make include: {included_file}')
                target = None
                continue
            candidate = line
            specific = TARGET_ASSIGNMENT.match(line)
            if specific and ASSIGNMENT.match(specific.group(2)):
                candidate = specific.group(2)
            match = ASSIGNMENT.match(candidate)
            if match:
                protected = candidate.startswith('override ')
                assignments.setdefault(match.group(2), []).append(
                    (protected, match.group(3), active | references(candidate)))
                target = None
            elif line.startswith('\t') and target is not None:
                recipes[target].append((line, active | references(line)))
            elif specific and not line.startswith((' ', '\t', '#')):
                target = specific.group(1).strip()
                recipes.setdefault(target, [])
                recipes[target].append(('', active | references(specific.group(2))))
            else:
                target = None
        if guards:
            raise AssertionError(f'unclosed Make conditional: {file}')

    visit(path, set(), set())
    return assignments, recipes


def gate_variables(path):
    assignments, recipes = make_structure(path)
    if not RECIPE_TARGETS <= recipes.keys():
        raise AssertionError('missing gate recipe')
    if not LANE_VARIABLES <= assignments.keys():
        raise AssertionError('missing lane variable')
    pending = set(LANE_VARIABLES) | {
        'GATED_TARGETS', 'GATE_SILENCE_SECONDS', 'TE_GATE_LOCK_WAIT',
        'SHELL', '.SHELLFLAGS',
    }
    for target in RECIPE_TARGETS:
        for _, found in recipes[target]:
            pending.update(found)
    discovered = set()
    while pending:
        variable = pending.pop()
        if variable in discovered:
            continue
        discovered.add(variable)
        for _, _, found in assignments.get(variable, []):
            pending.update(found - discovered)
    unprotected = {
        variable for variable in discovered if variable not in ALLOW_OVERRIDES
        and (variable not in assignments or not all(entry[0] for entry in assignments[variable]))
    }
    return discovered, unprotected, assignments


def dagger_recipe_targets(path):
    source = path.read_text()
    assignments, recipes = make_structure(path)
    definitions = dict(re.findall(r'(?ms)^(?:override )?define ([A-Za-z0-9_-]+)\n(.*?)^endef$', source))
    variables = {
        name for name, entries in assignments.items()
        if any(re.search(r'\bdagger\s+call\b', value) for _, value, _ in entries)
    }
    macros = {
        name for name, body in definitions.items()
        if re.search(r'\bdagger\s+call\b', body)
    }
    while True:
        expanded_variables = variables | {
            name for name, entries in assignments.items()
            if any(references(value) & (variables | macros)
                   for _, value, _ in entries)
        }
        expanded_macros = macros | {
            name for name, body in definitions.items()
            if references(body) & (variables | macros)
        }
        if expanded_variables == variables and expanded_macros == macros:
            break
        variables, macros = expanded_variables, expanded_macros
    targets = {
        name for name, lines in recipes.items()
        if any(re.search(r'\bdagger\s+call\b', line)
               or references(line) & (variables | macros) for line, _ in lines)
    }
    return targets


def guarded_targets(source):
    assignments = re.findall(r'(?m)^override GATED_TARGETS := (.+)$', source)
    if len(assignments) != 1:
        raise AssertionError('expected one protected GATED_TARGETS assignment')
    names = assignments[0].split()
    if len(names) != len(set(names)):
        raise AssertionError('duplicate guarded target')
    return set(names)


class GateMakeVariableTests(unittest.TestCase):
    def test_guarded_targets_equal_dagger_recipes_and_indirect_targets(self):
        source = (ROOT / 'Makefile').read_text()
        direct = dagger_recipe_targets(ROOT / 'Makefile')
        guarded = guarded_targets(source)
        self.assertGreater(len(direct), 0)
        self.assertGreater(len(guarded), 0)
        self.assertTrue(direct.isdisjoint(GATED_INDIRECT_TARGETS))
        self.assertEqual(guarded, direct | GATED_INDIRECT_TARGETS)
        self.assertIn('install-cli: build-cli', source)

    def test_removing_each_guarded_target_is_caught(self):
        source = (ROOT / 'Makefile').read_text()
        guarded = guarded_targets(source)
        self.assertGreater(len(guarded), 0)
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'Makefile'
            for target in sorted(guarded):
                with self.subTest(target=target):
                    prefix, assignment = source.split('override GATED_TARGETS := ', 1)
                    names, suffix = assignment.split('\n', 1)
                    remaining = [name for name in names.split() if name != target]
                    self.assertEqual(len(remaining), len(guarded) - 1)
                    path.write_text(prefix + 'override GATED_TARGETS := '
                                    + ' '.join(remaining) + '\n' + suffix)
                    expected = dagger_recipe_targets(path) | GATED_INDIRECT_TARGETS
                    self.assertNotEqual(guarded_targets(path.read_text()), expected)
                    self.assertEqual(expected - guarded_targets(path.read_text()), {target})

    def test_gate_recipe_variables_are_protected(self):
        found, missing, _ = gate_variables(ROOT / 'Makefile')
        self.assertGreaterEqual(len(found), 41)
        self.assertEqual(missing, set())
        self.assertIn('GATE_WRAP', found)
        self.assertIn('SHELL', found)
        self.assertIn('.SHELLFLAGS', found)

    def test_each_protected_variable_mutation_is_caught(self):
        source = (ROOT / 'Makefile').read_text()
        found, missing, assignments = gate_variables(ROOT / 'Makefile')
        self.assertEqual(missing, set())
        protected = sorted(found - ALLOW_OVERRIDES)
        self.assertGreaterEqual(len(protected), 35)
        caught = set()
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / 'Makefile'
            for variable in protected:
                with self.subTest(variable=variable):
                    self.assertIn(variable, assignments)
                    pattern = rf'(?m)^override ({re.escape(variable)}\s*[:?+]?=)'
                    mutated, count = re.subn(pattern, r'\1', source)
                    self.assertEqual(count, sum(entry[0] for entry in assignments[variable]))
                    self.assertGreater(count, 0)
                    path.write_text(mutated)
                    _, offenders, _ = gate_variables(path)
                    self.assertEqual(offenders, {variable})
                    caught.add(variable)
        self.assertEqual(len(caught), len(protected))

    def test_lock_key_matches_exported_routing_for_override_combinations(self):
        engine_cases = (
            ({}, (), 'docker-container://file-engine'),
            ({'_EXPERIMENTAL_DAGGER_RUNNER_HOST': 'docker-container://env-engine'},
             (), 'docker-container://env-engine'),
            ({}, ('_EXPERIMENTAL_DAGGER_RUNNER_HOST=docker-container://cli-route',),
             'docker-container://cli-route'),
            ({}, ('DAGGER_ENGINE=docker-container://cli-engine',),
             'docker-container://cli-engine'),
            ({'_EXPERIMENTAL_DAGGER_RUNNER_HOST': 'docker-container://env-engine'},
             ('DAGGER_ENGINE=docker-container://cli-engine',
              '_EXPERIMENTAL_DAGGER_RUNNER_HOST=docker-container://conflict-engine'),
             'docker-container://cli-engine'),
            ({'_EXPERIMENTAL_DAGGER_RUNNER_HOST': 'docker-container://env-engine'},
             ('DAGGER_ENGINE=',), ''),
        )
        docker_cases = (
            ({}, (), 'ssh://file-docker'),
            ({'DOCKER_HOST': 'ssh://env-docker'}, (), 'ssh://env-docker'),
            ({}, ('DOCKER_HOST=ssh://cli-docker',), 'ssh://cli-docker'),
            ({}, ('DAGGER_DOCKER_HOST=ssh://cli-dagger-docker',),
             'ssh://cli-dagger-docker'),
            ({'DOCKER_HOST': 'ssh://env-docker'},
             ('DAGGER_DOCKER_HOST=ssh://cli-dagger-docker',),
             'ssh://cli-dagger-docker'),
            ({}, ('DOCKER_HOST=ssh://cli-docker',
                  'DAGGER_DOCKER_HOST=ssh://cli-dagger-docker'),
             'ssh://cli-dagger-docker'),
        )
        self.assertEqual(len(engine_cases) * len(docker_cases), 36)
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
            (root / 'tools/ci').mkdir(parents=True)
            for name in ('gate.py', 'read_dagger_var.py'):
                shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
            (root / '.env.dagger').write_text(
                '_EXPERIMENTAL_DAGGER_RUNNER_HOST=docker-container://file-engine\n'
                'DOCKER_HOST=ssh://file-docker\n')
            (root / 'probe.mk').write_text(
                'route-probe:\n'
                '\t@python3 -c \'import json, os, sys; print(json.dumps(['
                'os.environ.get("_EXPERIMENTAL_DAGGER_RUNNER_HOST"), '
                'os.environ.get("DOCKER_HOST"), sys.argv[1]]))\' '
                "'$(GATE_LOCK)'\n")
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            environment = os.environ.copy()
            for name in ('DAGGER_ENGINE', 'DAGGER_DOCKER_HOST', 'DOCKER_HOST',
                         '_EXPERIMENTAL_DAGGER_RUNNER_HOST'):
                environment.pop(name, None)
            checked = 0
            for engine_environment, engine_variables, expected_engine in engine_cases:
                for docker_environment, docker_variables, expected_docker in docker_cases:
                    with self.subTest(engine=engine_variables,
                                      docker=docker_variables):
                        routed_environment = {
                            **environment, **engine_environment, **docker_environment,
                        }
                        result = subprocess.run(
                            ['make', '--silent', '-f', 'Makefile', '-f', 'probe.mk',
                             'route-probe', *engine_variables, *docker_variables],
                            cwd=root, env=routed_environment, capture_output=True,
                            text=True, check=False)
                        self.assertEqual(result.returncode, 0, result.stderr)
                        engine, docker, lock = json.loads(result.stdout)
                        self.assertEqual(engine, expected_engine)
                        expected_route_docker = (
                            expected_docker if expected_engine or docker_variables
                            or 'DOCKER_HOST' in docker_environment else None)
                        self.assertEqual(docker, expected_route_docker)
                        expected = subprocess.run(
                            ['python3', 'tools/ci/gate.py', 'lock-path',
                             '--engine', engine, '--docker-host', docker or ''],
                            cwd=root, capture_output=True, text=True, check=True)
                        self.assertEqual(lock, expected.stdout.strip())
                        checked += 1
            self.assertEqual(checked, len(engine_cases) * len(docker_cases))

    def test_conditionals_functions_target_variables_and_includes_are_traversed(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / 'Makefile').write_text('''INCLUDE_NAME = more.mk
include $(INCLUDE_NAME)
ifeq ($(GATE_WRAP),1)
gate-wrapped:
\t$(ENTRY)
else ifneq ($(OTHER),)
verify:
\t$(if $(IF_SWITCH),$(or $(FIRST),$(SECOND)),$(FALLBACK))
endif
ifdef DEFINED_SWITCH
verify-fast: override TARGET_VAR = $(TARGET_VALUE)
verify-fast:
\t$(TARGET_VAR)
endif
ifndef UNDEFINED_SWITCH
override DAGGER_RUN = $(LANE_VALUE)
override WATCH_DAGGER_CALL = $(WATCH_VALUE)
override GATED_TARGETS = verify verify-fast gate-wrapped
endif
''')
            (root / 'more.mk').write_text('''ifneq ($(INCLUDE_GUARD),)
override ENTRY = $(INCLUDED_VALUE)
endif
''')
            found, missing, _ = gate_variables(root / 'Makefile')
            expected = {
                'INCLUDE_NAME', 'GATE_WRAP', 'ENTRY', 'OTHER', 'IF_SWITCH',
                'FIRST', 'SECOND', 'FALLBACK', 'DEFINED_SWITCH', 'TARGET_VAR',
                'TARGET_VALUE', 'UNDEFINED_SWITCH', 'DAGGER_RUN', 'LANE_VALUE',
                'WATCH_DAGGER_CALL', 'WATCH_VALUE', 'GATED_TARGETS',
                'INCLUDE_GUARD', 'INCLUDED_VALUE', 'GATE_SILENCE_SECONDS',
                'TE_GATE_LOCK_WAIT', 'SHELL', '.SHELLFLAGS',
            }
            self.assertEqual(found, expected)
            self.assertEqual(missing, expected - {
                'ENTRY', 'TARGET_VAR', 'DAGGER_RUN', 'WATCH_DAGGER_CALL',
                'GATED_TARGETS', 'GATE_SILENCE_SECONDS', 'TE_GATE_LOCK_WAIT',
            })
            variants = (
                ('more.mk', 'override ENTRY', 'ENTRY'),
                ('Makefile', 'verify-fast: override TARGET_VAR', 'TARGET_VAR'),
            )
            for name, assignment, offender in variants:
                with self.subTest(offender=offender):
                    path = root / name
                    original = path.read_text()
                    self.assertIn(assignment, original)
                    path.write_text(original.replace(assignment,
                                                     assignment.replace('override ', '')))
                    _, offenders, _ = gate_variables(root / 'Makefile')
                    self.assertEqual(offenders, missing | {offender})
                    path.write_text(original)

    def test_command_line_dagger_override_cannot_make_green_evidence(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
            (root / 'tools/ci').mkdir(parents=True)
            for name in ('gate.py', 'read_dagger_var.py'):
                shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            result = subprocess.run(
                ['make', '-n', 'verify', 'DAGGER_CALL=true',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                cwd=root, env=os.environ.copy(), capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn('-- dagger call --progress plain -m ci verify', result.stdout)
            self.assertNotIn('-- true -m ci verify', result.stdout)
            self.assertFalse((root / '.gate.log').exists())
            self.assertFalse((root / '.gate.sha').exists())
            bypass = subprocess.run(
                ['make', '-n', 'verify', 'MAKECMDGOALS=fmt',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                cwd=root, env=os.environ.copy(), capture_output=True, text=True, check=False)
            self.assertNotEqual(bypass.returncode, 0)
            self.assertIn('MAKECMDGOALS cannot be overridden', bypass.stderr)
            payload = '1"; touch injected; exit 0 #'
            self.assertNotIn('$(GATE_SILENCE_SECONDS)',
                             (ROOT / 'Makefile').read_text())
            injected = subprocess.run(
                ['make', '-n', 'verify', f'GATE_SILENCE_SECONDS={payload}',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                cwd=root, env=os.environ.copy(), capture_output=True, text=True, check=False)
            self.assertNotEqual(injected.returncode, 0)
            self.assertIn('GATE_SILENCE_SECONDS must be a finite positive number', injected.stderr)
            self.assertNotIn(payload, injected.stdout)
            self.assertFalse((root / 'injected').exists())
            self.assertFalse((root / '.gate.log').exists())
            self.assertFalse((root / '.gate.sha').exists())
            lane = subprocess.run(
                ['make', '-n', 'fmt', f'GATE_SILENCE_SECONDS={payload}',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                cwd=root, env=os.environ.copy(), capture_output=True, text=True, check=False)
            self.assertNotEqual(lane.returncode, 0)
            self.assertIn('GATE_SILENCE_SECONDS must be a finite positive number', lane.stderr)
            self.assertNotIn(payload, lane.stdout)

    def test_lock_wait_does_not_become_shell_syntax(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
            (root / 'tools/ci').mkdir(parents=True)
            for name in ('gate.py', 'read_dagger_var.py'):
                shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            payload = '1"; touch injected; exit 0 #'
            result = subprocess.run(
                ['make', '-n', 'verify', f'TE_GATE_LOCK_WAIT={payload}',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                cwd=root, env=os.environ.copy(), capture_output=True,
                text=True, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('invalid int value', result.stderr)
            self.assertNotIn(payload, result.stdout)
            self.assertFalse((root / 'injected').exists())

    def test_one_settings_read_feeds_every_dagger_setting(self):
        cases = (
            ('GATE_LANES=3\nGATE_CARGO_JOBS=5\nDOCKER_HOST=ssh://engine\n',
             0, 'jobs=[5] lanes=[3] docker=[ssh://engine]'),
            ('GATE_LANES=0\n', 2, 'Invalid .env.dagger assignment'),
        )
        checked = 0
        for settings, status, expected in cases:
            with self.subTest(settings=settings), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
                (root / 'tools/ci').mkdir(parents=True)
                for name in ('gate.py', 'read_dagger_var.py'):
                    shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
                subprocess.run(['git', 'init', '-q', str(root)], check=True)
                (root / '.env.dagger').write_text(settings)
                (root / 'probe.mk').write_text(
                    'print-settings:\n'
                    '\t@echo "jobs=[$(GATE_CARGO_JOBS)] lanes=[$(GATE_LANES)] '
                    'docker=[$(DAGGER_DOCKER_HOST)]"\n')
                environment = os.environ.copy()
                environment.pop('DOCKER_HOST', None)
                result = subprocess.run(
                    ['make', '-f', 'Makefile', '-f', 'probe.mk', 'print-settings',
                     'DAGGER_ENGINE=tcp://fixture.invalid:1234'],
                    cwd=root, env=environment, capture_output=True, text=True,
                    check=False)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertIn(expected, result.stdout + result.stderr)
                checked += 1
        self.assertEqual(checked, len(cases))

    def test_command_line_verify_minutes_beat_the_file_and_are_validated(self):
        cases = (
            ('60', 0, "--verify-minutes='60'"),
            ('', 0, "--verify-minutes='30'"),
            ('abc', 2, 'Invalid .env.dagger assignment'),
            ('1.5', 2, 'Invalid .env.dagger assignment'),
            ('060', 2, 'Invalid .env.dagger assignment'),
        )
        checked = 0
        for value, status, expected in cases:
            with self.subTest(value=value), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
                (root / 'tools/ci').mkdir(parents=True)
                for name in ('gate.py', 'read_dagger_var.py'):
                    shutil.copyfile(ROOT / 'tools/ci' / name, root / 'tools/ci' / name)
                subprocess.run(['git', 'init', '-q', str(root)], check=True)
                (root / '.env.dagger').write_text('GATE_VERIFY_MINUTES=30\n')
                (root / 'probe.mk').write_text(
                    'print-sizing:\n\t@echo "$(GATE_SIZING_ARGS)"\n')
                environment = os.environ.copy()
                environment.pop('DOCKER_HOST', None)
                override = [f'GATE_VERIFY_MINUTES={value}'] if value else []
                result = subprocess.run(
                    ['make', '-f', 'Makefile', '-f', 'probe.mk', 'print-sizing',
                     'DAGGER_ENGINE=tcp://fixture.invalid:1234', *override],
                    cwd=root, env=environment, capture_output=True, text=True,
                    check=False)
                self.assertEqual(result.returncode, status, result.stderr)
                self.assertIn(expected, result.stdout + result.stderr)
                checked += 1
        self.assertEqual(checked, len(cases))

    def test_engine_inputs_are_quoted_in_parse_time_shell_calls(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(ROOT / 'Makefile', root / 'Makefile')
            (root / 'tools/ci').mkdir(parents=True)
            shutil.copyfile(ROOT / 'tools/ci/gate.py', root / 'tools/ci/gate.py')
            reader = (ROOT / 'tools/ci/read_dagger_var.py').read_text()
            self.assertIn(GUARDED_GIT_SECONDS, reader)
            (root / 'tools/ci/read_dagger_var.py').write_text(
                reader.replace(GUARDED_GIT_SECONDS, LOADED_GIT_SECONDS))
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            environment = os.environ.copy()
            environment['GATE_PROBE_SECONDS'] = LOADED_PROBE_SECONDS
            variables = (
                'DAGGER_ENGINE', 'DAGGER_DOCKER_HOST', 'DOCKER_HOST',
                '_EXPERIMENTAL_DAGGER_RUNNER_HOST',
            )
            payloads = (
                'x"; touch injected; exit 0 #',
                "x'; touch injected; exit 0 #",
            )
            found = gate_variables(ROOT / 'Makefile')[0]
            self.assertEqual(found & set(variables), set(variables))
            self.assertGreaterEqual(len(found & set(variables)), 4)
            for variable in variables:
                for payload in payloads:
                    with self.subTest(variable=variable, payload=payload):
                        arguments = ['make', '-n', 'verify', f'{variable}={payload}']
                        if variable not in ('DAGGER_ENGINE',
                                            '_EXPERIMENTAL_DAGGER_RUNNER_HOST'):
                            arguments.append('DAGGER_ENGINE=tcp://fixture.invalid:1234')
                        result = subprocess.run(
                            arguments, cwd=root, env=environment,
                            capture_output=True, text=True, check=False)
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertFalse((root / 'injected').exists())
                        self.assertFalse((root / '.gate.log').exists())
                        self.assertFalse((root / '.gate.sha').exists())
