"""NGG-4143 real-cargo evidence: a run continues where a hard-killed run stopped.

Usage: cargo_resume_real.py [--baseline DIR]   (DIR holds the pre-change tools/ci for the control)

Builds a three crate workspace (fx-a <- fx-b <- fx-c) through cargo_snapshot.py, hard-kills the
whole process group while fx-b's build script holds, and resumes. Prints one JSON document with
which crates cargo reported as fresh, what the snapshot cleaned, and what the test binary saw.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

TOOLS = Path(__file__).resolve().parents[1]
OLD_TIME = 1
WAIT_SECONDS = 240
TEST_ARGS = ['test', '--locked', '--no-run', '--all-targets', '--message-format=json-render-diagnostics']
BUILD_RS = '''use std::{fs, path::PathBuf, thread, time::Duration};
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    if root.join("hold").exists() {
        fs::write(root.join("holding"), "x").unwrap();
        thread::sleep(Duration::from_secs(600));
    }
}
'''
TEST_BODY = '''#[cfg(test)]
mod tests {
    #[test]
    fn sees_current_source_of_a() {
        assert_eq!(fx_b::value(), std::env::var("EXPECT_A").unwrap());
    }
}
'''


def write_workspace(root):
    (root / 'Cargo.toml').write_text('[workspace]\nresolver = "2"\nmembers = ["crates/a", "crates/b", "crates/c"]\n')
    (root / 'rust-toolchain.toml').write_text(
        (TOOLS.parents[1] / 'rust-toolchain.toml').read_text())
    for name, dependency in (('a', None), ('b', 'a'), ('c', 'b')):
        crate = root / 'crates' / name
        (crate / 'src').mkdir(parents=True)
        manifest = f'[package]\nname = "fx-{name}"\nversion = "0.1.0"\nedition = "2021"\n'
        if name == 'b':
            manifest += 'build = "build.rs"\n'
        if dependency:
            manifest += f'[dependencies]\nfx-{dependency} = {{ path = "../{dependency}" }}\n'
        (crate / 'Cargo.toml').write_text(manifest)
    (root / 'crates' / 'a' / 'src' / 'lib.rs').write_text('pub fn value() -> &\'static str { "a-v1" }\n')
    (root / 'crates' / 'b' / 'src' / 'lib.rs').write_text('pub fn value() -> &\'static str { fx_a::value() }\n')
    (root / 'crates' / 'b' / 'build.rs').write_text(BUILD_RS)
    (root / 'crates' / 'c' / 'src' / 'lib.rs').write_text(
        'pub fn value() -> &\'static str { fx_b::value() }\n' + TEST_BODY.replace('fx_b::', 'fx_b::'))
    (root / 'crates' / 'c' / 'src' / 'lib.rs').write_text(
        'pub fn value() -> &\'static str { fx_b::value() }\n'
        '#[cfg(test)]\nmod tests {\n    #[test]\n    fn sees_current_source_of_a() {\n'
        '        assert_eq!(fx_b::value(), std::env::var("EXPECT_A").unwrap());\n    }\n}\n')
    for path in (root / 'crates').rglob('*.*'):
        os.utime(path, (OLD_TIME, OLD_TIME))


def environment(root):
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(('CARGO', 'RUSTC', 'NGG_CARGO'))}
    env.update(CARGO_TARGET_DIR=str(root / 'target'), NGG_CARGO_CACHE_TARGET=str(root / 'target'),
               CARGO_NET_OFFLINE='true', CARGO_INCREMENTAL='0', CARGO_BUILD_JOBS='4')
    return env


def events(stderr):
    found = []
    for line in stderr.splitlines():
        if line.startswith('cargo snapshot: {'):
            try:
                found.append(json.loads(line.removeprefix('cargo snapshot: ')))
            except ValueError:
                pass
    return found


def summarize(stdout):
    """Per target: reason compiler-artifact messages with their fresh flag."""
    summary = {}
    executable = None
    for line in stdout.splitlines():
        if not line.startswith('{'):
            continue
        message = json.loads(line)
        if message.get('reason') != 'compiler-artifact':
            continue
        target = message['target']
        label = f"{message['package_id'].rsplit('#', 1)[-1].split('@')[0]}:{'+'.join(target['kind'])}" \
                f"{':test' if message['profile'].get('test') else ''}"
        summary[label] = message['fresh']
        if message['profile'].get('test') and message.get('executable') and 'fx-c' in label:
            executable = message['executable']
    return summary, executable


def run(tools, root, arguments, env, **extra):
    return subprocess.run([sys.executable, str(tools / 'cargo_snapshot.py'), *arguments],
                          cwd=root, env=env, capture_output=True, text=True, timeout=WAIT_SECONDS, **extra)


def abort(tools, root, env, arguments=TEST_ARGS, raw=False):
    """Start the build in its own process group and SIGKILL the group while fx-b's script holds."""
    (root / 'hold').write_text('x')
    command = ['cargo', *arguments] if raw else [sys.executable, str(tools / 'cargo_snapshot.py'), *arguments]
    process = subprocess.Popen(command, cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                               start_new_session=True)
    finished_a = False
    deadline = time.monotonic() + WAIT_SECONDS
    os.set_blocking(process.stdout.fileno(), False)
    buffer = ''
    while time.monotonic() < deadline:
        try:
            chunk = os.read(process.stdout.fileno(), 65536)
        except BlockingIOError:
            chunk = None
        if chunk:
            buffer += chunk.decode(errors='replace')
            finished_a = sum('#fx-a@' in line and '"compiler-artifact"' in line
                             for line in buffer.splitlines()) >= 2  # fx-a lib and fx-a lib test
        if finished_a and (root / 'holding').exists():
            break
        time.sleep(0.05)
    else:
        os.killpg(process.pid, signal.SIGKILL)
        raise RuntimeError('fx-a never finished while fx-b was holding')
    time.sleep(2)  # a real abort comes seconds after a crate finished; the marker write takes milliseconds
    os.killpg(process.pid, signal.SIGKILL)
    process.wait()
    (root / 'hold').unlink()
    (root / 'holding').unlink()
    markers = sorted((root / 'target' / '.gitvane-units-v1').glob('*.json')) \
        if (root / 'target' / '.gitvane-units-v1').is_dir() else []
    return {'returncode': process.returncode, 'a_finished_seen': finished_a,
            'markers': [json.loads(path.read_text())['package'] for path in markers]}


def scenario(tools, label, edit_a=False, raw=False):
    with tempfile.TemporaryDirectory(prefix='ngg-4143-real-') as name:
        root = Path(name)
        write_workspace(root)
        env = environment(root)
        subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=root, env=env, check=True,
                       capture_output=True)
        result = {'scenario': label, 'abort': abort(tools, root, env, raw=raw)}
        if edit_a:
            source = root / 'crates' / 'a' / 'src' / 'lib.rs'
            source.write_text('pub fn value() -> &\'static str { "a-v2" }\n')
            os.utime(source, (OLD_TIME, OLD_TIME))  # the hazard: new content, old mtime
        if raw:
            finished = subprocess.run(['cargo', *TEST_ARGS], cwd=root, env=env, capture_output=True,
                                      text=True, timeout=WAIT_SECONDS)
        else:
            finished = run(tools, root, TEST_ARGS, env)
        result['resume_returncode'] = finished.returncode
        if finished.returncode:
            result['resume_stderr_tail'] = finished.stderr[-1500:]
            return result
        fresh, executable = summarize(finished.stdout)
        result['fresh'] = dict(sorted(fresh.items()))
        result['snapshot_events'] = [
            {key: value for key, value in event.items() if key != 'elapsed_s'}
            for event in events(finished.stderr)
            if event.get('event') in ('clean_selection', 'kept_finished', 'units_unavailable')]
        expected = 'a-v2' if edit_a else 'a-v1'
        test = subprocess.run([executable, '--quiet'], env=dict(env, EXPECT_A=expected),
                              capture_output=True, text=True, timeout=WAIT_SECONDS)
        result['test_binary_expects'] = expected
        result['test_binary_passed'] = test.returncode == 0
        return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--baseline', type=Path)
    options = parser.parse_args()
    report = []
    if options.baseline:
        report.append(scenario(options.baseline, 'baseline: resume after abort'))
    report.append(scenario(TOOLS, 'new: resume after abort'))
    if options.baseline:
        report.append(scenario(options.baseline, 'baseline: resume after abort, fx-a edited with an old mtime',
                               edit_a=True))
    report.append(scenario(TOOLS, 'new: resume after abort, fx-a edited with an old mtime', edit_a=True))
    report.append(scenario(TOOLS, 'control: plain cargo after abort, fx-a edited with an old mtime',
                           edit_a=True, raw=True))
    print(json.dumps(report, indent=1))


if __name__ == '__main__':
    main()
