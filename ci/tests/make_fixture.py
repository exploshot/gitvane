from pathlib import Path
import os
import shlex
import shutil
import subprocess
import sys


GATE_LOCK_SNIPPET = 'import sys; sys.path.insert(0, sys.argv[1]); import gate; print(gate.gate_lock(*sys.argv[2:]))'


def gate_lock_run(gate, cwd, engine):
    return subprocess.run([sys.executable, '-c', GATE_LOCK_SNIPPET, str(gate.parent), engine, '', ''],
                          cwd=cwd, capture_output=True, text=True)


class FixtureRepositoryError(RuntimeError):
    pass


def initialize_fixture_repository(root):
    git = os.environ.get('NGG_GIT_REAL_BIN') or shutil.which('git')
    if git is None:
        raise FixtureRepositoryError('git executable is required for the Makefile fixture')
    try:
        subprocess.run([git, 'init', '--quiet', str(root)],
                       cwd=Path(root).resolve().anchor,
                       capture_output=True, text=True, check=True)
    except (OSError, subprocess.CalledProcessError) as error:
        raise FixtureRepositoryError(f'Cannot initialize Makefile fixture repository at {root}') from error
    if not (Path(root) / '.git').is_dir():
        raise FixtureRepositoryError(f'Missing Makefile fixture repository at {root}')
    return git


def fixture_gate_lock(root, engine):
    gate = Path(root) / 'tools/ci/gate.py'
    try:
        result = gate_lock_run(gate, root, engine)
        result.check_returncode()
    except (OSError, subprocess.CalledProcessError) as error:
        raise FixtureRepositoryError(f'Cannot resolve Makefile fixture gate lock at {root}') from error
    lock = Path(result.stdout.strip())
    if lock.parent != (Path(root) / '.git').resolve() or lock.suffix != '.lock':
        raise FixtureRepositoryError(f'Invalid Makefile fixture gate lock at {root}: {lock}')
    return lock


def install_dagger_fixture(binary, exporter):
    dagger = Path(binary) / 'dagger'
    dagger.write_text(
        '#!/bin/sh\n'
        '[ "$1" = call ] && [ "$2" = --progress ] && [ "$3" = plain ] || exit 99\n'
        'shift 3\n'
        f'exec {shlex.quote(str(exporter))} "$@"\n')
    dagger.chmod(0o700)
