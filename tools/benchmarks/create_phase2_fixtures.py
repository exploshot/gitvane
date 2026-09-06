#!/usr/bin/env python3
"""Create reproducible NGG-37 Git fixtures; refuses to overwrite a directory."""
import argparse
import json
from pathlib import Path
import subprocess
import time


def git(path, *args):
    return subprocess.check_output(['git', '-C', str(path), *args], text=True).strip()


def create(root, name, count, merges):
    path = root / name
    path.mkdir()
    subprocess.run(['git', 'init', '-q', '-b', 'main', str(path)], check=True)
    process = subprocess.Popen(['git', '-C', str(path), 'fast-import', '--quiet'], stdin=subprocess.PIPE)
    if process.stdin is None:
        raise RuntimeError('fast-import stdin unavailable')
    main = None
    side = None
    for index in range(count):
        mark = index + 1
        is_side = merges and index % 20 == 10
        branch = 'side' if is_side else 'main'
        parent = main
        lines = [f'commit refs/heads/{branch}', f'mark :{mark}',
                 f'committer Benchmark <benchmark@example.invalid> {1700000000 + index} +0000',
                 f'data {len(str(index))}', str(index)]
        if parent is not None:
            lines.append(f'from :{parent}')
        if merges and index % 20 == 19 and side is not None:
            lines.append(f'merge :{side}')
        lines.extend(['M 100644 inline fixture.txt', 'data 12', 'fixture data', ''])
        process.stdin.write(('\n'.join(lines) + '\n').encode())
        if is_side:
            side = mark
        else:
            main = mark
    process.stdin.close()
    if process.wait() != 0:
        raise RuntimeError('fast-import failed')
    git(path, 'reset', '--hard', 'main')
    observed = int(git(path, 'rev-list', '--all', '--count'))
    if observed != count:
        raise RuntimeError(f'Expected {count} reachable commits, observed {observed}')
    return {'path': str(path), 'commits': observed, 'head': git(path, 'rev-parse', 'HEAD'),
            'mergeCommits': int(git(path, 'rev-list', '--all', '--merges', '--count'))}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('directory', type=Path)
    parser.add_argument('--commits', type=int, default=100_001)
    args = parser.parse_args()
    if args.commits < 100:
        parser.error('--commits must be at least 100')
    root = args.directory.resolve()
    root.mkdir(parents=True, exist_ok=False)
    start = time.monotonic()
    fixtures = [create(root, 'linear', args.commits, False), create(root, 'merges', args.commits, True)]
    for index in range(3):
        git(Path(fixtures[1]['path']), 'worktree', 'add', '-q', '-b', f'benchmark-{index}',
            str(root / f'worktree-{index}'), f'HEAD~{index + 1}')
    metadata = {'git': subprocess.check_output(['git', '--version'], text=True).strip(),
                'fixtures': fixtures, 'worktrees': 4, 'generationSeconds': time.monotonic() - start}
    (root / 'fixture.json').write_text(json.dumps(metadata, indent=2) + '\n')
    print(json.dumps(metadata))


if __name__ == '__main__':
    main()
