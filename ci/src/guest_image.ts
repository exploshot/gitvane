import { CacheSharingMode, Directory, type Platform, type Secret, dag } from '@dagger.io/dagger'
import { GUEST_ARCHITECTURES, NATIVE_GUEST_IMAGE_PACKAGE, selectNativeGuestArchitecture } from './guest_arch.js'
import { NIX_IMAGE } from './sidecar_bundle.js'

const GUEST_SOURCE = ['flake.nix', 'flake.lock', 'rust-toolchain.toml', 'nix/**', 'docs/guest-image-licenses.md', 'tools/ci/guest_licence_coverage.py']
const NIX_CACHE_PATH = '/nix-binary-cache'
const NIX_CACHE_VOLUME = 'ngg-guest-image-nix-binary-cache'
const NIX_CACHE_STORE = `file://${NIX_CACHE_PATH}?compression=zstd`
const NIX_CONFIG = [
  'experimental-features = nix-command flakes',
  'sandbox = false',
  'filter-syscalls = false',
  'accept-flake-config = true',
  `extra-substituters = file://${NIX_CACHE_PATH}`,
  'require-sigs = false',
].join('\n')
const CLOSURE_TOP_COUNT = 20
const EXPECTED_BASE_PACKAGES = 11
const EXPECTED_LAYERS = 5
const REPACK_PLATFORM = 'linux/amd64' as Platform
const REPACK_FLAKE = '.#packages.x86_64-linux'
const REPACK_SOURCE = [
  ...GUEST_SOURCE,
  'tools/ci/**/*.py',
  'crates/shared-types/src/guest_package.rs',
  'crates/workspace-runtime/src/guest_image_pins.txt',
]

function nixContainer(source: Directory, include: string[]) {
  return dag.container({ platform: REPACK_PLATFORM })
    .from(NIX_IMAGE)
    .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include }))
    .withMountedCache(NIX_CACHE_PATH, dag.cacheVolume(NIX_CACHE_VOLUME), { sharing: CacheSharingMode.Locked })
    .withWorkdir('/src')
    .withEnvVariable('NIX_CONFIG', NIX_CONFIG)
}

export function guestImageSources(source: Directory): Directory {
  return nixContainer(source, GUEST_SOURCE)
    .withExec(['sh', '-ec', `sources=$(nix build -L --no-link --print-out-paths ${REPACK_FLAKE}.guest-image-sources)
      mkdir /guest-sources
      cp "$sources"/* /guest-sources/`])
    .directory('/guest-sources')
}

export function guestImageRepack(source: Directory, registryToken: Secret): Directory {
  return nixContainer(source, REPACK_SOURCE)
    .withMountedDirectory('/sources', guestImageSources(source))
    .withEnvVariable('GUEST_IMAGE_PACKAGE', 'gitvane-guest')
    .withSecretVariable('GUEST_SOURCE_TOKEN', registryToken)
    .withExec(['sh', '-ec', `tools=$(nix build -L --no-link --print-out-paths ${REPACK_FLAKE}.guest-repack-tools)
      PATH="$tools/bin:$PATH" python3 tools/ci/repack_guest_image.py \
        --pins crates/workspace-runtime/src/guest_image_pins.txt \
        --sources /sources --output /guest-repack`])
    .directory('/guest-repack')
}

export async function guestImage(source: Directory, requestedArch: string): Promise<Directory> {
  const enginePlatform = await dag.defaultPlatform()
  const arch = selectNativeGuestArchitecture(requestedArch, enginePlatform)
  const imagePackage = NATIVE_GUEST_IMAGE_PACKAGE
  return dag.container({ platform: GUEST_ARCHITECTURES[arch] as Platform })
    .from(NIX_IMAGE)
    .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: GUEST_SOURCE }))
    .withMountedCache(NIX_CACHE_PATH, dag.cacheVolume(NIX_CACHE_VOLUME), { sharing: CacheSharingMode.Locked })
    .withWorkdir('/src')
    .withEnvVariable('NIX_CONFIG', NIX_CONFIG)
    .withExec(['sh', '-ec', `image=$(nix build -L --no-link --print-out-paths .#packages.${arch}.${imagePackage})
      python=$(nix build -L --no-link --print-out-paths .#packages.${arch}.guest-image-report-python)
      nix eval --raw .#packages.${arch}.guest-image-sources.index > /tmp/guest-components
      nix-store -qR --include-outputs $(nix path-info --derivation .#packages.${arch}.${imagePackage} .#packages.${arch}.guest-image-report-python) > /tmp/guest-build-closure
      xargs nix-store --check-validity --print-invalid < /tmp/guest-build-closure > /tmp/guest-build-invalid
      grep -vxF -f /tmp/guest-build-invalid /tmp/guest-build-closure > /tmp/guest-build-valid
      xargs nix copy --to "${NIX_CACHE_STORE}" < /tmp/guest-build-valid
      mkdir -p /guest-image
      cp -R "$image"/. /guest-image/
      chmod -R u+w /guest-image
      "$python/bin/python3" nix/verify-guest-kernel.py /guest-image/base/kernel /guest-image/base/kernel.config /guest-image/base/kernel.required.config /guest-image/base/manifest.json
      "$python/bin/python3" - /guest-image '${CLOSURE_TOP_COUNT}' '${EXPECTED_BASE_PACKAGES}' '${EXPECTED_LAYERS}' <<'PY'
import json
import pathlib
import subprocess
import sys

image = pathlib.Path(sys.argv[1])
limit = int(sys.argv[2])
expected_base = int(sys.argv[3])
expected_layers = int(sys.argv[4])
base = image / 'base'
sys.path.insert(0, '/src')
from tools.ci.guest_licence_coverage import uncovered
components = pathlib.Path('/tmp/guest-components').read_text().split()
store_names = set()
manifest = json.loads((base / 'manifest.json').read_text())
layers = sorted((image / 'layers').iterdir())
if len(manifest['packages']) != expected_base or len(layers) != expected_layers:
    raise SystemExit('guest package or layer population mismatch')
if {layer.name for layer in layers} != {entry['name'] for entry in manifest['layers']}:
    raise SystemExit('guest layer manifest mismatch')
if manifest['userLayerDevice'] != {'name': 'user', 'device': '/dev/vdg',
                                   'mountPoint': '/run/gitvane/layers/user'}:
    raise SystemExit('guest user layer device mismatch')
for directory in [base, *layers]:
    entry = json.loads((directory / 'manifest.json').read_text())
    roots = [package['storePath'] for package in entry['packages']] if directory == base else entry['packages']
    if not roots:
        raise SystemExit('empty guest package roots')
    result = subprocess.run(['nix', 'path-info', '-rS', '--json', *roots], check=True, capture_output=True, text=True)
    members = [{'storePath': path, 'narBytes': details['narSize'], 'closureBytes': details['closureSize']}
               for path, details in json.loads(result.stdout).items()]
    if not members:
        raise SystemExit('empty guest closure')
    store_names.update(member['storePath'].split('-', 1)[1] for member in members)
    report = json.loads((directory / 'size-report.json').read_text()) if directory == base else {
        'uncompressedBytes': entry['uncompressedBytes'], 'shippedBytes': entry['shippedBytes']}
    report['arch'] = manifest['arch']
    report['topContributors'] = sorted(members, key=lambda member: member['narBytes'], reverse=True)[:limit]
    (directory / 'size-report.json').write_text(json.dumps(report, sort_keys=True, indent=2) + '\\n')
missing = uncovered(store_names, components)
if missing:
    raise SystemExit('no licence text collected for: ' + ', '.join(missing))
PY`])
    .directory('/guest-image')
}
