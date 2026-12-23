import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import urllib.error
import urllib.request


COMMIT = re.compile(r'[0-9a-f]{40}')
PULL_REQUEST = re.compile(r'[1-9][0-9]{0,8}')
SIGN_OFF = re.compile(r'^Signed-off-by: [^<\n]*[^<\s][^<\n]*<([^<>\s]+)>\s*$', re.IGNORECASE | re.MULTILINE)
PAGE_SIZE = 100
MAX_PAGES = 10
TIMEOUT_SECONDS = 30
PRIVATE_NAMES = {'.env', '.env.dagger', '.env.dagger.local', '.env.guest-registry', '.env.op', '.envrc.local',
                 '.mcp.json', 'agents.override.md', 'claude.local.md', 'claude.md', 'gemini.md'}
PRIVATE_FOLDERS = {'.agents', '.claude', '.codex', '.cursor', '.direnv', '.gemini'}
PRIVATE_ROOTS = ('tools/shims', 'tools/youtrack')
PRIVATE_MESSAGE = 'these paths run on a maintainer\'s computer and must not be tracked: {paths}'
ROOT = Path(__file__).resolve().parents[2]
VERIFIED_ENVIRONMENT = 'verified'
MISSING_SIGN_OFF = '''Thank you for the contribution. These commits have no `Signed-off-by` line with the address of their author:

{commits}

Run `git rebase --signoff origin/main`, push again and tell us here. `CONTRIBUTING.md` explains what the line means.'''


def private_paths(paths):
    found = []
    for path in paths:
        folded = path.casefold()
        parts = folded.split('/')
        if (parts[-1] in PRIVATE_NAMES or PRIVATE_FOLDERS.intersection(parts)
                or any(folded == root or folded.startswith(f'{root}/') for root in PRIVATE_ROOTS)):
            found.append(path)
    return found


def tracked_private_paths(root=ROOT):
    listing = subprocess.run(['git', 'ls-files', '-z'], cwd=root, capture_output=True, check=True,
                             timeout=TIMEOUT_SECONDS)
    found = private_paths(filter(None, os.fsdecode(listing.stdout).split('\0')))
    return PRIVATE_MESSAGE.format(paths=', '.join(found)) if found else None


def refuse_private_paths(commit):
    answer = call(f'git/trees/{commit}?recursive=1')
    if answer['truncated']:
        raise ValueError('the tree of this commit is too large to check')
    found = private_paths(entry['path'] for entry in answer['tree'])
    if found:
        raise ValueError(PRIVATE_MESSAGE.format(paths=', '.join(found)))


def call(path, payload=None):
    request = urllib.request.Request(
        f"{os.environ['GITHUB_API_URL']}/repos/{os.environ['GITHUB_REPOSITORY']}/{path}",
        data=None if payload is None else json.dumps(payload).encode(),
        headers={'Accept': 'application/vnd.github+json', 'Content-Type': 'application/json',
                 'Authorization': f"Bearer {os.environ['GH_TOKEN']}"})
    with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as response:
        return json.load(response)


def new_commits(commit):
    base = os.environ['GITHUB_SHA']
    commits = []
    for page in range(1, MAX_PAGES + 1):
        answer = call(f'compare/{base}...{commit}?per_page={PAGE_SIZE}&page={page}')
        if answer['behind_by']:
            raise ValueError('main has commits this one lacks; it cannot land as it is, bring it up to date and read it again')
        commits.extend(answer['commits'])
        if len(commits) >= answer['total_commits']:
            return commits
    raise ValueError(f'more than {PAGE_SIZE * MAX_PAGES} new commits cannot be checked')


def unsigned(commits, owner):
    missing = []
    for entry in commits:
        details = entry['commit']
        by_owner = entry['author'] is not None and entry['author'].get('login') == owner
        signed = {address.lower() for address in SIGN_OFF.findall(details['message'])}
        if len(entry['parents']) < 2 and not by_owner and details['author']['email'].lower() not in signed:
            missing.append(entry['sha'])
    return missing


def admit(commit, pull_request):
    if pull_request:
        if not PULL_REQUEST.fullmatch(pull_request):
            raise ValueError('the pull request must be a number')
        head = call(f'pulls/{pull_request}')['head']['sha']
        if head != commit:
            raise ValueError(f'pull request {pull_request} now ends at another commit; read it again and approve that one')
    refuse_private_paths(commit)
    exempt = None if pull_request else os.environ['GITHUB_REPOSITORY_OWNER']
    missing = unsigned(new_commits(commit), exempt)
    if missing:
        message = MISSING_SIGN_OFF.format(commits='\n'.join(f'- {name}' for name in missing))
        if pull_request:
            call(f'issues/{pull_request}/comments', {'body': message})
        raise ValueError(message)


def record(commit):
    deployment = call('deployments', {'ref': commit, 'environment': VERIFIED_ENVIRONMENT, 'auto_merge': False,
                                      'required_contexts': []})
    if deployment['sha'] != commit:
        raise ValueError('GitHub recorded another commit')
    call(f"deployments/{int(deployment['id'])}/statuses", {'state': 'success', 'auto_inactive': False})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('action', choices=('admit', 'record', 'tracked'))
    action = parser.parse_args().action
    try:
        if action == 'tracked':
            failure = tracked_private_paths()
            if failure:
                raise ValueError(failure)
            return
        commit = os.environ['COMMIT']
        if not COMMIT.fullmatch(commit):
            raise ValueError('name the full 40-character commit id')
        if action == 'admit':
            admit(commit, os.environ['PULL_REQUEST'])
        else:
            record(commit)
    except (OSError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as error:
        raise SystemExit(f'approved commit: {error}') from error


if __name__ == '__main__':
    main()
