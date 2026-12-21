import argparse
import hashlib
import io
import os
from pathlib import Path
import tarfile
import tempfile
import tomllib
import urllib.parse
import urllib.request

ROOT = Path(__file__).resolve().parents[2]
PINS_PATH = ROOT / 'vendor/PINS.toml'
VENDOR_ROOT = ROOT / 'vendor'
CRATES_DOWNLOAD_URL = 'https://static.crates.io/crates'
DOWNLOAD_TIMEOUT_SECONDS = 120
ARCHIVE_SUFFIX = '.crate'
VENDOR_GLOB = 'gpui-*'
ARCHIVE_ONLY_FILES = frozenset({'Cargo.toml.orig', 'Cargo.lock'})


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def load_pins(path):
    crates = tomllib.loads(path.read_text()).get('crate', [])
    if not crates:
        raise ValueError(f'{path} pins no crates')
    names = [crate['name'] for crate in crates]
    duplicated = sorted({name for name in names if names.count(name) > 1})
    if duplicated:
        raise ValueError(f'{path} pins {duplicated} more than once')
    return crates


def archive_file(archive_directory, crate):
    return archive_directory / f"{crate['name']}-{crate['version']}{ARCHIVE_SUFFIX}"


def archive_bytes(archive_directory, crate, fetch):
    path = archive_file(archive_directory, crate)
    if not path.is_file():
        if not fetch:
            raise FileNotFoundError(f'{path} is missing; pass --fetch to download it')
        url = f"{CRATES_DOWNLOAD_URL}/{crate['name']}/{urllib.parse.quote(path.name)}"
        with urllib.request.urlopen(url, timeout=DOWNLOAD_TIMEOUT_SECONDS) as response:
            data = response.read()
        if sha256(data) != crate['registry_sha256']:
            raise ValueError(f"{url} does not match registry_sha256 of {crate['name']}")
        path.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as partial:
            try:
                partial.write(data)
                partial.flush()
                os.replace(partial.name, path)
            except BaseException:
                Path(partial.name).unlink(missing_ok=True)
                raise
    data = path.read_bytes()
    if sha256(data) != crate['registry_sha256']:
        raise ValueError(f"{path} does not match registry_sha256 of {crate['name']}")
    return data


def archive_hashes(data, crate):
    prefix = f"{crate['name']}-{crate['version']}/"
    hashes = {}
    with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz') as archive:
        for member in archive:
            if member.issym() or member.islnk():
                raise ValueError(f"{crate['name']} archive member {member.name} is a link")
            if not member.isfile():
                continue
            if not member.name.startswith(prefix):
                raise ValueError(f"{crate['name']} archive member {member.name} is outside {prefix}")
            hashes[member.name[len(prefix):]] = sha256(archive.extractfile(member).read())
    return hashes


def tree_hashes(tree):
    paths = list(tree.rglob('*'))
    links = [path for path in paths if path.is_symlink() or path.is_file() and path.stat().st_nlink != 1]
    if links:
        raise ValueError(f'{tree} contains links: {sorted(path.as_posix() for path in links)}')
    return {path.relative_to(tree).as_posix(): sha256(path.read_bytes())
            for path in paths if path.is_file()}


def drift(crate, archived, vendored):
    name = crate['name']
    patched = crate.get('patched_files', {})
    findings = []
    if bool(crate.get('local_patch')) != bool(patched):
        findings.append(f'{name}: local_patch and patched_files must be declared together')
    removed = crate.get('removed_dirs', [])
    for prefix in removed:
        if not prefix.endswith('/'):
            findings.append(f'{name}: removed directory {prefix} must end in /')
        if not any(path.startswith(prefix) for path in archived):
            findings.append(f'{name}: removed directory {prefix} is not in the archive')
        findings.extend(f'{name}: {path} is declared removed but present'
                        for path in sorted(vendored) if path.startswith(prefix))
    for path in sorted(archived.keys() | vendored.keys() | patched.keys()):
        actual = vendored.get(path)
        if actual is None and path in archived and path.startswith(tuple(removed)):
            continue
        if path in patched:
            if patched[path] == archived.get(path):
                findings.append(f'{name}: {path} is declared patched but equals the archive')
            if actual != patched[path]:
                findings.append(f'{name}: patched file {path} differs from its declared hash')
        elif actual is None and path not in ARCHIVE_ONLY_FILES:
            findings.append(f'{name}: {path} is missing from the vendored tree')
        elif actual != archived.get(path) and actual is not None:
            findings.append(f'{name}: {path} {"is not in the archive" if path not in archived else "differs from the archive"}')
    return findings


def check(pins_path, vendor_root, archive_directory, fetch):
    crates = load_pins(pins_path)
    pinned = {crate['name'] for crate in crates}
    findings = [f'{name}: vendored directory has no pin'
                for name in sorted(path.name for path in vendor_root.glob(VENDOR_GLOB)
                                   if path.is_dir() and path.name not in pinned)]
    files = 0
    for crate in crates:
        vendored = tree_hashes(vendor_root / crate['name'])
        if not vendored:
            raise ValueError(f"{crate['name']} has no vendored files")
        archived = archive_hashes(archive_bytes(archive_directory, crate, fetch), crate)
        files += len(vendored)
        findings.extend(drift(crate, archived, vendored))
    return len(crates), files, findings


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('archive_directory', type=Path)
    parser.add_argument('--fetch', action='store_true')
    arguments = parser.parse_args()
    crates, files, findings = check(PINS_PATH, VENDOR_ROOT, arguments.archive_directory, arguments.fetch)
    print(f'vendor pins: crates={crates} files={files} drift={len(findings)}')
    if findings:
        raise ValueError('\n'.join(findings))


if __name__ == '__main__':
    main()
