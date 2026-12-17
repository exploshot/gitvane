#!/usr/bin/env python3
import importlib.machinery
import importlib.util
import sys
from pathlib import Path

HOOK = Path(__file__).resolve().parents[2] / '.claude' / 'hooks' / 'git' / 'pre-push'
DEFAULT_REMOTE = 'origin/main'
DEFAULT_LOCAL = 'HEAD'
MODULE_NAME = 'pre_push'


def load_hook():
    loader = importlib.machinery.SourceFileLoader(MODULE_NAME, str(HOOK))
    spec = importlib.util.spec_from_loader(MODULE_NAME, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


def commands(hook, remote, local):
    update = hook.Update(hook.MAIN_REF, hook.git('rev-parse', local + hook.COMMIT_PEEL),
                         hook.MAIN_REF, hook.git('rev-parse', remote + hook.COMMIT_PEEL))
    return [hook.lane_command(package, targets)
            for package, targets in hook.lane_requirements(update).items()]


if __name__ == '__main__':
    arguments = sys.argv[1:]
    if len(arguments) > 2:
        raise SystemExit('usage: touched_lanes.py [REMOTE_SHA [LOCAL_SHA]]')
    remote, local = (arguments + [DEFAULT_REMOTE, DEFAULT_LOCAL][len(arguments):])
    try:
        print('\n'.join(commands(load_hook(), remote, local)))
    except Exception as error:
        raise SystemExit(f'touched lanes: {error}') from error
