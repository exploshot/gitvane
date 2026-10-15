import importlib.util
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock
import subprocess
import signal
import os
import tarfile
import time
import shutil
import threading


SOURCE = Path(__file__).resolve().parents[1] / 'gate.py'
CANONICAL_COMMAND = ['dagger', 'call', '--progress', 'plain', '-m', 'ci',
                     'verify', '--source=.', '--run-id=']
SPEC = importlib.util.spec_from_file_location('gate', SOURCE)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class Arguments:
    def __init__(self, **values):
        self.__dict__.update(values)


class GateSupervisorTests(unittest.TestCase):
    def test_noncanonical_supervised_command_cannot_stamp(self):
        cases = (
            ['true', '-m', 'ci', 'verify', '--source=.'],
            [*CANONICAL_COMMAND[:8], '--tests=false', *CANONICAL_COMMAND[8:]],
        )
        self.assertEqual(len(cases), 2)
        for command in cases:
            with self.subTest(command=command):
                with tempfile.TemporaryDirectory() as temporary:
                    root = Path(temporary)
                    args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                                     stamp=root / 'gate.sha', command=command)
                    args.stamp.write_text('stale-revision\n')
                    with mock.patch.object(gate, 'git') as git:
                        with mock.patch.object(gate, 'run') as runner:
                            self.assertEqual(gate.verify(args), 1)
                    git.assert_not_called()
                    runner.assert_not_called()
                    self.assertFalse(args.stamp.exists())
                    self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))

    def test_both_gate_targets_use_preflight_and_supervisor(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        targets = {}
        for name in ('verify-fast', 'verify'):
            marker = f'\n{name}:\n'
            self.assertIn(marker, make)
            targets[name] = make.split(marker, 1)[1].split('\n\n', 1)[0]
        self.assertEqual(len(targets), 2)
        for name, recipe in targets.items():
            action = 'run' if name == 'verify-fast' else 'verify'
            self.assertIn('$(GATE_SCRIPT) preflight', recipe)
            self.assertIn('|| exit 1', recipe.split('$(GATE_SCRIPT) preflight', 1)[1].split(f'$(GATE_SCRIPT) {action}', 1)[0])
            self.assertIn(f'$(GATE_SCRIPT) {action}', recipe)
            self.assertIn('$(GATE_DAGGER_RUN) verify', recipe)
        self.assertIn('--stamp "$(GATE_SHA)"', targets['verify'])
        self.assertNotIn('git rev-parse HEAD > .gate.sha', targets['verify'])

    def test_verify_fast_preserves_green_evidence_and_streams_output(self):
        make = (SOURCE.parents[2] / 'Makefile').read_text()
        fast = make.split('\nverify-fast:\n', 1)[1].split('\n\n', 1)[0]
        self.assertNotIn('rm -f .gate.log .gate.sha', fast)
        self.assertIn('$(GATE_SCRIPT) run --stream', fast)
        self.assertIn('override GATE_SILENCE_DEFAULT_SECONDS := 1500', make)
        self.assertIn('GATE_SILENCE_SECONDS ?= $(GATE_SILENCE_DEFAULT_SECONDS)', make)
        self.assertIn('ifeq ($(DAGGER_ENGINE),)\noverride DAGGER_LOCAL_DEFAULT := yes', make)
        self.assertIn('override DOCKER_HOST := $(DAGGER_DOCKER_HOST)', make)
        self.assertIn('ifneq ($(DOCKER_HOST),)', make)
        self.assertIn('export DOCKER_HOST', make)
        self.assertIn('unexport DOCKER_HOST', make)
        self.assertIn('override DAGGER_DEV_SHELL := nix develop --command', make)
        self.assertIn('override DAGGER_CALL := dagger call --progress plain', make)
        self.assertIn('DAGGER_RUN := $(DAGGER_PREFLIGHT)$(DAGGER_DEV_SHELL) python3 $(GATE_SCRIPT) lane', make)
        self.assertIn('rm -f "$(GATE_RAW_LOG).fast.verdict"', fast)

    def test_stalled_full_gate_keeps_raw_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            def stalled(_args):
                args.raw.write_text('partial output\n')
                gate.verdict(args.log, gate.STALLED, 'fixture timeout')
                return 1
            def git(*arguments):
                return '' if arguments[0] == 'status' else 'fixture-revision'
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=stalled):
                        self.assertEqual(gate.verify(args), 1)
            self.assertEqual(args.raw.read_text(), 'partial output\n')
            self.assertEqual(args.log.read_text().splitlines()[0], gate.STALLED)
            self.assertFalse(args.stamp.exists())

    def test_head_move_during_gate_rejects_green_stamp(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            args.stamp.write_text('stale-revision\n')
            head = ['first-revision']
            queries = []
            def git(*arguments):
                queries.append(arguments)
                if arguments[0] == 'status':
                    return ''
                if arguments[-1] == 'HEAD^{commit}':
                    return head[0]
                return 'first-tree'
            def moved(_args):
                args.raw.write_text('fixture passed\n')
                head[0] = 'second-revision'
                return 0
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=moved) as runner:
                        self.assertEqual(gate.verify(args), 1)
            runner.assert_called_once()
            self.assertEqual(queries[0], ('rev-parse', '--verify', 'HEAD^{commit}'))
            self.assertEqual(queries[2], ('status', '--porcelain', '--untracked-files=all'))
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def test_head_move_away_and_back_gates_captured_export(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            head = ['first-revision']
            exports = []

            def git(*arguments):
                if arguments[0] == 'status':
                    return ''
                return head[0] if arguments[-1] == 'HEAD^{commit}' else 'first-tree'

            def export(revision, source):
                exports.append((revision, source))
                (source / 'revision.txt').write_text(revision)

            def completed(gate_args):
                head[0] = 'second-revision'
                sources = [argument for argument in gate_args.command
                           if argument.startswith('--source=')]
                self.assertEqual(len(sources), 1)
                self.assertEqual(len(exports), 1)
                source = Path(sources[0].split('=', 1)[1])
                self.assertEqual(source, exports[0][1])
                self.assertEqual((source / 'revision.txt').read_text(), 'first-revision')
                head[0] = 'first-revision'
                args.raw.write_text('fixture passed\n')
                return 0

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision', side_effect=export):
                    with mock.patch.object(gate, 'run', side_effect=completed):
                        self.assertEqual(gate.verify(args), 0)
            self.assertEqual(len(exports), 1)
            self.assertEqual(exports[0][0], 'first-revision')
            self.assertFalse(exports[0][1].exists())
            self.assertEqual(args.stamp.read_text(), 'first-revision\n')

    def test_head_move_away_and_back_executes_captured_module(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            live = root / 'live'
            (live / 'ci/src').mkdir(parents=True)
            (live / 'ci/src/index.ts').write_text('revision A')
            finished = root / 'finished'
            launcher = root / 'dagger'
            launcher.write_text(
                '#!/usr/bin/env python3\n'
                'import os\n'
                'from pathlib import Path\n'
                'import sys\n'
                'arguments = sys.argv[1:]\n'
                "module = Path(arguments[arguments.index('-m') + 1])\n"
                "source = Path(next(value.split('=', 1)[1] for value in arguments "
                "if value.startswith('--source=')))\n"
                "if not module.is_absolute(): module = Path(os.environ['LIVE_REPO']) / module\n"
                "if (Path.cwd() != source.resolve() or module != source / 'ci' "
                "or module.joinpath('src/index.ts').read_text() != 'revision A'): sys.exit(3)\n"
                "Path(os.environ['FINISHED']).write_text('revision A')\n"
                "print('fixture passed', flush=True)\n")
            launcher.chmod(0o700)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', silence_seconds=5, stream=False,
                             command=CANONICAL_COMMAND.copy())
            head = ['revision A']

            def git(*arguments):
                if arguments[0] == 'status':
                    return ''
                if arguments[-1] == 'HEAD^{commit}':
                    return 'revision A' if finished.exists() else head[0]
                return 'tree A'

            def export(revision, source):
                self.assertEqual(revision, 'revision A')
                (source / 'ci/src').mkdir(parents=True)
                (source / 'ci/src/index.ts').write_text('revision A')
                head[0] = 'revision B'
                (live / 'ci/src/index.ts').write_text('revision B')

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision', side_effect=export):
                    with mock.patch.dict(os.environ, {'LIVE_REPO': str(live),
                                                      'FINISHED': str(finished),
                                                      'PATH': f'{root}{os.pathsep}{os.environ["PATH"]}'}):
                        self.assertEqual(gate.verify(args), 0)
            self.assertEqual(finished.read_text(), 'revision A')
            self.assertEqual(args.stamp.read_text(), 'revision A\n')

    def test_verify_rejects_unpinned_module(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            cases = (['dagger', 'verify', '--source=.'],
                     ['dagger', '-m', 'other', 'verify', '--source=.'],
                     ['dagger', '-m', 'ci', '--mod', 'other', 'verify', '--source=.'],
                     ['dagger', '--mod=ci', 'verify', '--source=.'],
                     ['dagger', '-m', 'ci', 'verify', '--source=.', '--source', '/live'])
            self.assertGreater(len(cases), 0)
            for command in cases:
                with self.subTest(command=command):
                    with self.assertRaises(ValueError):
                        gate.command_with_source(command, source)

    def test_verify_pins_command_line_module_alias(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            command = ['dagger', '--mod', 'ci', 'call', 'verify', '--source=.']
            self.assertEqual(gate.command_with_source(command, source),
                             ['dagger', '--mod', str(source / 'ci'), 'call', 'verify',
                              f'--source={source}'])

    def test_export_revision_archives_exact_commit(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            source.mkdir()

            def archive(command, **options):
                self.assertEqual(command, ['git', 'archive', '--format=tar', 'captured-revision'])
                self.assertEqual(options['cwd'], gate.ROOT)
                self.assertTrue(options['check'])
                content = b'captured tree'
                entry = tarfile.TarInfo('revision.txt')
                entry.size = len(content)
                with tarfile.open(fileobj=options['stdout'], mode='w') as output:
                    output.addfile(entry, io.BytesIO(content))

            with mock.patch.object(gate.subprocess, 'run', side_effect=archive) as runner:
                gate.export_revision('captured-revision', source)
            runner.assert_called_once()
            self.assertEqual((source / 'revision.txt').read_bytes(), b'captured tree')

    def test_export_revision_rejects_unsafe_members(self):
        cases = (tarfile.TarInfo('/absolute.txt'),
                 tarfile.TarInfo('../traversal.txt'),
                 tarfile.TarInfo('nested/../../traversal.txt'),
                 tarfile.TarInfo('escape-link'),
                 tarfile.TarInfo('device'))
        self.assertGreater(len(cases), 0)
        cases[3].type = tarfile.SYMTYPE
        cases[3].linkname = '../traversal.txt'
        cases[4].type = tarfile.CHRTYPE

        for member in cases:
            with self.subTest(member=member.name):
                with tempfile.TemporaryDirectory() as temporary:
                    root = Path(temporary)
                    source = root / 'source'
                    source.mkdir()

                    def archive(_command, **options):
                        with tarfile.open(fileobj=options['stdout'], mode='w') as output:
                            output.addfile(member)

                    with mock.patch.object(gate.subprocess, 'run', side_effect=archive):
                        with self.assertRaises(ValueError):
                            gate.export_revision('captured-revision', source)
                    self.assertEqual(list(source.iterdir()), [])
                    self.assertFalse((root / 'traversal.txt').exists())

    def test_export_revision_retains_internal_symlink(self):
        with tempfile.TemporaryDirectory() as temporary:
            source = Path(temporary) / 'source'
            source.mkdir()

            def archive(_command, **options):
                content = b'captured tree'
                entry = tarfile.TarInfo('revision.txt')
                entry.size = len(content)
                link = tarfile.TarInfo('current.txt')
                link.type = tarfile.SYMTYPE
                link.linkname = 'revision.txt'
                with tarfile.open(fileobj=options['stdout'], mode='w') as output:
                    output.addfile(entry, io.BytesIO(content))
                    output.addfile(link)

            with mock.patch.object(gate.subprocess, 'run', side_effect=archive):
                gate.export_revision('captured-revision', source)
            self.assertTrue((source / 'current.txt').is_symlink())
            self.assertEqual((source / 'current.txt').read_bytes(), b'captured tree')

    def test_interrupted_verify_summarizes_failure_without_a_prior_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            args.stamp.write_text('stale-revision\n')

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def interrupted(_args):
                self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))
                args.raw.write_text('ERROR: test_fixture (fixture.GateTests.test_fixture)\n')
                raise KeyboardInterrupt

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=interrupted):
                        with self.assertRaises(KeyboardInterrupt):
                            gate.verify(args)
            self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))
            self.assertIn('test_fixture', args.log.read_text())
            self.assertFalse(args.stamp.exists())

    def test_interrupted_export_does_not_summarize_previous_raw_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            previous = b'ERROR: previous_test (fixture.GateTests.previous_test)\n'
            args.raw.write_bytes(previous)
            args.stamp.write_text('stale-revision\n')

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision', side_effect=KeyboardInterrupt):
                    with mock.patch.object(gate, 'summarize_failure') as summarize:
                        with mock.patch.object(gate, 'run') as runner:
                            with self.assertRaises(KeyboardInterrupt):
                                gate.verify(args)
            summarize.assert_not_called()
            runner.assert_not_called()
            self.assertEqual(args.raw.read_bytes(), previous)
            self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))
            self.assertNotIn('previous_test', args.log.read_text())
            self.assertFalse(args.stamp.exists())

    def test_interrupted_run_without_output_does_not_summarize_previous_raw_log(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            args.raw.write_text('ERROR: previous_test (fixture.GateTests.previous_test)\n')

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def interrupted(_args):
                self.assertFalse(args.raw.exists())
                raise KeyboardInterrupt

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=interrupted) as runner:
                        with mock.patch.object(gate, 'summarize_failure') as summarize:
                            with self.assertRaises(KeyboardInterrupt):
                                gate.verify(args)
            runner.assert_called_once()
            summarize.assert_not_called()
            self.assertFalse(args.raw.exists())
            self.assertEqual(args.log.read_text().splitlines(),
                             [gate.RED, 'Gate verification interrupted before command output was created'])
            self.assertFalse(args.stamp.exists())

    def test_binary_child_failure_reaches_summary(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            failure = b'ERROR: binary_test (fixture.GateTests.binary_test)\xff\n'

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def failed(gate_args):
                gate_args.raw.write_bytes(failure)
                with gate_args.log.open('ab') as output:
                    output.write(failure)
                return 1

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=failed):
                        with mock.patch.object(gate, 'summarize_failure') as summarize:
                            self.assertEqual(gate.verify(args), 1)
            summarize.assert_called_once_with(args.log, args.raw)
            self.assertIn(failure, args.log.read_bytes())
            self.assertFalse(args.stamp.exists())

    def test_live_gate_log_keeps_failing_name_before_summary(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=5, stream=False, live_log=True,
                             command=[sys.executable, '-c',
                                      'print("ERROR: test_fixture (fixture.GateTests.test_fixture)", flush=True); raise SystemExit(1)'])
            gate.verdict(args.log, gate.RED, 'verification started')
            self.assertEqual(gate.run(args), 1)
            self.assertTrue(args.log.read_text().startswith(gate.RED + '\n'))
            self.assertIn('test_fixture', args.log.read_text())

    def test_failed_summary_preserves_live_named_test_failure(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha',
                             command=CANONICAL_COMMAND.copy())
            failure = 'ERROR: test_fixture (fixture.GateTests.test_fixture)\n'

            def git(*arguments):
                return '' if arguments[0] == 'status' else 'captured-revision'

            def failed(gate_args):
                self.assertTrue(gate_args.live_log)
                gate_args.raw.write_text(failure)
                with gate_args.log.open('a') as output:
                    output.write(failure)
                return 1

            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=failed):
                        with mock.patch.object(gate.subprocess, 'run',
                                               side_effect=subprocess.CalledProcessError(1, 'summary')) as summary:
                            self.assertEqual(gate.verify(args), 1)
            summary.assert_called_once_with(
                [sys.executable, str(gate.GATE_SUMMARY), 'summary', str(args.raw)],
                capture_output=True, check=True)
            log = args.log.read_text()
            self.assertTrue(log.startswith(gate.RED + '\n'))
            self.assertIn(failure, log)
            self.assertIn('Cannot summarize gate failure', log)
            self.assertEqual(args.raw.read_text(), failure)
            self.assertFalse(args.stamp.exists())

    def test_git_queries_use_export_repository(self):
        result = mock.Mock(stdout='captured-revision\n')
        with mock.patch.object(gate.subprocess, 'run', return_value=result) as runner:
            self.assertEqual(gate.git('rev-parse', 'HEAD'), 'captured-revision')
        runner.assert_called_once_with(['git', 'rev-parse', 'HEAD'], cwd=gate.ROOT,
                                       capture_output=True, text=True, check=True)

    def test_dirty_tree_after_gate_rejects_green_stamp(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            statuses = iter(('', ' M changed-file'))
            def git(*arguments):
                if arguments[0] == 'status':
                    return next(statuses)
                return 'first-revision' if arguments[-1] == 'HEAD^{commit}' else 'first-tree'
            def completed(_args):
                args.raw.write_text('fixture passed\n')
                return 0
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=completed) as runner:
                        self.assertEqual(gate.verify(args), 1)
            runner.assert_called_once()
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def test_dirty_tree_before_gate_skips_command(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            args.stamp.write_text('stale-revision\n')
            def git(*arguments):
                return ' M changed-file' if arguments[0] == 'status' else 'captured-revision'
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'run') as runner:
                    self.assertEqual(gate.verify(args), 1)
            runner.assert_not_called()
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)
            self.assertFalse(args.stamp.exists())

    def test_unchanged_revision_stamps_captured_head(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             stamp=root / 'gate.sha', command=CANONICAL_COMMAND.copy())
            def git(*arguments):
                if arguments[0] == 'status':
                    return ''
                return 'captured-revision' if arguments[-1] == 'HEAD^{commit}' else 'captured-tree'
            def completed(_args):
                args.raw.write_text('fixture passed\n')
                return 0
            with mock.patch.object(gate, 'git', side_effect=git):
                with mock.patch.object(gate, 'export_revision'):
                    with mock.patch.object(gate, 'run', side_effect=completed) as runner:
                        self.assertEqual(gate.verify(args), 0)
            runner.assert_called_once()
            self.assertEqual(args.stamp.read_text(), 'captured-revision\n')
            self.assertTrue(args.log.read_text().startswith('GATE GREEN\n'))
            self.assertFalse(args.raw.exists())

    def test_remote_live_export_releases_advisory_lock_on_success(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            shutil.copyfile(SOURCE.parents[2] / 'Makefile', root / 'Makefile')
            gate_copy = root / 'tools/ci/gate.py'
            gate_copy.parent.mkdir(parents=True)
            shutil.copyfile(SOURCE, gate_copy)
            shutil.copyfile(SOURCE.with_name('read_dagger_var.py'),
                            gate_copy.with_name('read_dagger_var.py'))
            subprocess.run(['git', 'init', '-q', str(root)], check=True)
            binary = root / 'bin'
            binary.mkdir()
            nix = binary / 'nix'
            nix.write_text('#!/bin/sh\nshift 2\nexec "$@"\n')
            nix.chmod(0o700)
            exporter = binary / 'dagger'
            exporter.write_text(
                f'#!{sys.executable}\n'
                'import pathlib,sys\n'
                'path=next(arg.split("=",1)[1] for arg in sys.argv if arg.startswith("--path="))\n'
                'pathlib.Path(path).write_text("fixture")\n')
            exporter.chmod(0o700)
            lock = root / 'gate.lock'
            evidence = root / 'evidence.lock'
            result = subprocess.run(
                ['make', 'remote-live-testbin',
                 'DAGGER_ENGINE=tcp://fixture.invalid:1234', f'GATE_LOCK={lock}',
                 f'GATE_EVIDENCE_LOCK={evidence}',
                 'GATE_RAW_LOG=unused'],
                cwd=root, env={**os.environ, 'PATH': f'{binary}{os.pathsep}{os.environ["PATH"]}'},
                capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            derived = subprocess.run([sys.executable, str(gate_copy), 'lock-path',
                                      '--engine', 'tcp://fixture.invalid:1234',
                                      '--docker-host', ''], cwd=root, capture_output=True,
                                     text=True, check=True)
            derived_lock = Path(derived.stdout.strip())
            derived_evidence = subprocess.run(
                ['git', 'rev-parse', '--git-path', 'gate.evidence.lock'], cwd=root,
                capture_output=True, text=True, check=True)
            derived_evidence_lock = (root / derived_evidence.stdout.strip()).resolve()
            selected = [path.resolve() for path in root.glob('*.lock')]
            selected += [path.resolve() for path in (root / '.git').glob('*.lock')]
            self.assertEqual(len(selected), 2)
            self.assertEqual(set(selected), {derived_lock, derived_evidence_lock})
            self.assertFalse(lock.exists())
            self.assertFalse(evidence.exists())
            probe = subprocess.run([sys.executable, str(gate_copy), 'locked-shell',
                                    '--lock', str(derived_lock),
                                    '--evidence-lock', str(derived_evidence_lock),
                                    '--wait', '0', '--goal', 'probe', '--', '-c', 'true'],
                                   cwd=root, capture_output=True, text=True)
            self.assertEqual(probe.returncode, 0, probe.stderr)
            self.assertEqual((root / 'dist/live-remote/live_remote').read_text(), 'fixture')

    def test_stream_copies_child_output_to_raw_and_terminal(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1, stream=True,
                             command=[sys.executable, '-c', 'print("fixture output", flush=True)'])
            with mock.patch.object(gate.sys.stdout.buffer, 'write') as terminal:
                self.assertEqual(gate.run(args), 0)
            self.assertEqual(args.raw.read_text(), 'fixture output\n')
            terminal.assert_called()

    def test_successful_nix_ping_passes(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=0)):
                self.assertIsNone(gate.nix_check())

    def test_socket_failure_names_socket(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=False):
            self.assertIn('socket', gate.nix_check())

    def test_nix_protocol_failure_names_recovery(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=1)):
                failure = gate.nix_check()
        self.assertIn('protocol probe failed', failure)
        self.assertIn(gate.NIX_RECOVERY, failure)

    def test_nix_protocol_timeout_names_recovery(self):
        with mock.patch.object(gate.Path, 'is_socket', return_value=True):
            with mock.patch.object(gate.subprocess, 'run',
                                   side_effect=subprocess.TimeoutExpired('nix', gate.PROBE_DEFAULT_SECONDS)):
                self.assertIn(gate.NIX_RECOVERY, gate.nix_check())

    def test_probe_timeout_uses_environment_override(self):
        with mock.patch.dict(os.environ, {'GATE_PROBE_SECONDS': '12'}):
            with mock.patch.object(gate.Path, 'is_socket', return_value=True):
                with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=0)) as run:
                    self.assertIsNone(gate.nix_check())
        self.assertEqual(run.call_args.kwargs['timeout'], 12)

    def test_local_docker_probe_uses_environment_timeout(self):
        with mock.patch.dict(os.environ, {'GATE_PROBE_SECONDS': '12'}):
            with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
                with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=0)) as run:
                    self.assertIsNone(gate.engine_check('', ''))
        self.assertEqual(run.call_args.kwargs['timeout'], 12)

    def test_preflight_writes_red_first_line(self):
        with tempfile.TemporaryDirectory() as temporary:
            log = Path(temporary) / 'gate.log'
            args = Arguments(engine='docker-image://engine', docker_host='', log=log)
            with mock.patch.object(gate, 'nix_check', return_value='Nix daemon absent; recover: restart'):
                self.assertEqual(gate.preflight(args), 1)
            self.assertEqual(log.read_text().splitlines()[0], gate.RED)

    def test_unreachable_container_engine_names_recovery(self):
        result = mock.Mock(returncode=1, stdout='')
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate.subprocess, 'run', return_value=result):
                failure = gate.engine_check('docker-container://engine', '')
        self.assertIn('Dagger engine unreachable', failure)
        self.assertIn('docker info', failure)

    def test_timed_out_engine_is_named(self):
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate.subprocess, 'run',
                                   side_effect=subprocess.TimeoutExpired('docker info', 5)):
                failure = gate.engine_check('docker-container://engine', '')
        self.assertIn('Dagger engine unreachable', failure)
        self.assertIn('docker info', failure)

    def test_empty_engine_probes_local_docker_after_nix(self):
        with tempfile.TemporaryDirectory() as temporary:
            args = Arguments(engine='', docker_host='', log=Path(temporary) / 'gate.log')
            with mock.patch.object(gate, 'hook_index_check', return_value=None):
                with mock.patch.object(gate, 'nix_check', return_value=None) as nix:
                    with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
                        with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=0)) as run:
                            self.assertEqual(gate.preflight(args), 0)
            nix.assert_called_once_with()
            self.assertEqual(run.call_count, 1)
            self.assertEqual(run.call_args.args[0], ['docker', 'info'])

    def test_empty_engine_reports_local_docker_failure(self):
        with mock.patch.object(gate.shutil, 'which', return_value='/usr/bin/docker'):
            with mock.patch.object(gate.subprocess, 'run', return_value=mock.Mock(returncode=1)):
                failure = gate.engine_check('', '')
        self.assertIn('local Docker', failure)

    def test_signal_stops_child_before_supervisor_exits(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            child = root / 'child.pid'
            command = 'import os,time,pathlib; pathlib.Path(os.environ["CHILD_PID"]).write_text(str(os.getpid())); time.sleep(30)'
            process = subprocess.Popen([sys.executable, str(SOURCE), 'run',
                                        '--log', str(root / 'gate.log'),
                                        '--raw', str(root / 'gate.raw.log'),
                                        '--silence-seconds', '30',
                                        '--', sys.executable, '-c', command],
                                       env={**os.environ, 'CHILD_PID': str(child)})
            try:
                for _ in range(100):
                    if child.exists():
                        break
                    time.sleep(0.01)
                self.assertTrue(child.exists())
                process.send_signal(signal.SIGTERM)
                self.assertEqual(process.wait(timeout=5), 128 + signal.SIGTERM)
                with self.assertRaises(ProcessLookupError):
                    os.kill(int(child.read_text()), 0)
            finally:
                if process.poll() is None:
                    process.kill()
                    process.wait()

    def test_signal_handler_is_installed_before_spawn(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1, stream=False, command=['fixture'])
            def interrupted_spawn(*_args, **_kwargs):
                signal.raise_signal(signal.SIGTERM)
                raise OSError('fixture launch failure')
            with mock.patch.object(gate.subprocess, 'Popen', side_effect=interrupted_spawn):
                self.assertEqual(gate.run(args), 1)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)

    def test_signal_handler_does_not_wait_while_poll_is_locked(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=1, stream=False, command=['fixture'])
            poll_lock = threading.Lock()
            process = mock.Mock(pid=123, stdout=io.BufferedReader(io.BytesIO(b'')),
                                returncode=-signal.SIGTERM)
            def poll():
                with poll_lock:
                    signal.raise_signal(signal.SIGTERM)
                return None
            def wait(timeout=None):
                self.assertFalse(poll_lock.locked())
                return -signal.SIGTERM
            process.poll.side_effect = poll
            process.wait.side_effect = wait
            with mock.patch.object(gate.subprocess, 'Popen', return_value=process):
                with mock.patch.object(gate.os, 'killpg'):
                    self.assertEqual(gate.run(args), 128 + signal.SIGTERM)
            self.assertEqual(args.log.read_text().splitlines()[0], gate.RED)

    def test_silent_process_is_stopped_and_marked_stalled(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.1, stream=False,
                             command=[sys.executable, '-c', 'import time; time.sleep(30)'])
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                with mock.patch('sys.stderr') as stderr:
                    self.assertEqual(gate.run(args), 1)
            stderr.write.assert_called()
            self.assertEqual(args.log.read_text().splitlines()[0], gate.STALLED)

    def test_growing_log_survives_silence_bound(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            script = 'import time; [print(i, flush=True) or time.sleep(0.08) for i in range(5)]'
            args = Arguments(log=root / 'gate.log', raw=root / 'gate.raw.log',
                             silence_seconds=0.2, stream=False, command=[sys.executable, '-c', script])
            with mock.patch.object(gate, 'POLL_SECONDS', 0.02):
                self.assertEqual(gate.run(args), 0)
            self.assertFalse(args.log.exists())
