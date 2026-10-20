from pathlib import Path
import os
import shutil
import subprocess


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
