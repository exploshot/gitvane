from pathlib import Path
import os
import shlex
import shutil
import subprocess

from tools.ci.tests.gate_lock_probe import gate_lock_run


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
        '[ "$1" = -m ] && [ "$2" = ci ] && [ "$3" = --engine-slots=1 ] || exit 99\n'
        'shift 3\n'
        f'exec {shlex.quote(str(exporter))} -m ci "$@"\n')
    dagger.chmod(0o700)
