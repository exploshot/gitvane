import os
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from tools.ci.approved_commit import PAGE_SIZE, call

RUN_SECONDS_LIMIT = 30 * 60
ENGINE_WORKFLOWS = {f'.github/workflows/{name}' for name in ('verify.yml', 'desktop-bundles.yml', 'guest-image.yml')}
ACTIVE_STATUSES = ('queued', 'in_progress', 'pending', 'requested', 'waiting')


def other_engine_runs(own_run):
    found = set()
    for status in ACTIVE_STATUSES:
        answer = call(f'actions/runs?status={status}&per_page={PAGE_SIZE}')
        if answer['total_count'] > PAGE_SIZE:
            raise ValueError('too many active runs to check')
        found.update(run['html_url'] for run in answer['workflow_runs']
                     if run['path'] in ENGINE_WORKFLOWS and run['id'] != own_run)
    return sorted(found)


def start():
    others = other_engine_runs(int(os.environ['GITHUB_RUN_ID']))
    if others:
        raise ValueError(f'the engines are in use, start again after: {", ".join(others)}')
    with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as output:
        output.write(f'started={int(time.time())}\n')


def check():
    elapsed = int(time.time()) - int(os.environ['GUEST_RUN_STARTED'])
    if elapsed > RUN_SECONDS_LIMIT:
        raise ValueError(f'the run took {elapsed} s, the limit for the whole run is {RUN_SECONDS_LIMIT} s')


if __name__ == '__main__':
    try:
        {'start': start, 'check': check}[sys.argv[1]]()
    except (OSError, ValueError, KeyError) as error:
        raise SystemExit(f'guest image run refused: {error}') from error
