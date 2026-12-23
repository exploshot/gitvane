import argparse
import json
import os
import re
import urllib.error
import urllib.request


COMMIT = re.compile(r'[0-9a-f]{40}')
PULL_REQUEST = re.compile(r'[1-9][0-9]{0,8}')
SIGN_OFF = re.compile(r'^Signed-off-by: [^<\n]*[^<\s][^<\n]*<([^<>\s]+)>\s*$', re.IGNORECASE | re.MULTILINE)
PAGE_SIZE = 100
MAX_PAGES = 10
TIMEOUT_SECONDS = 30
VERIFIED_ENVIRONMENT = 'verified'
MISSING_SIGN_OFF = '''Thank you for the contribution. These commits have no `Signed-off-by` line with the address of their author:

{commits}

Run `git rebase --signoff origin/main`, push again and tell us here. `CONTRIBUTING.md` explains what the line means.'''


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
    parser.add_argument('action', choices=('admit', 'record'))
    action = parser.parse_args().action
    commit = os.environ['COMMIT']
    try:
        if not COMMIT.fullmatch(commit):
            raise ValueError('name the full 40-character commit id')
        if action == 'admit':
            admit(commit, os.environ['PULL_REQUEST'])
        else:
            record(commit)
    except (OSError, KeyError, TypeError, ValueError) as error:
        raise SystemExit(f'approved commit: {error}') from error


if __name__ == '__main__':
    main()
