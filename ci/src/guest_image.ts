import { Directory, dag } from '@dagger.io/dagger'
import { selectGuestArchitecture } from './guest_arch.js'

const NIX_IMAGE = 'nixos/nix:2.31.2@sha256:29fc5fe207f159ceb0143c25c19c774062fee02ce5eda118f3067547b3054894'
const GUEST_SOURCE = ['flake.nix', 'flake.lock', 'nix/**']
const NIX_CONFIG = 'experimental-features = nix-command flakes\nsandbox = false\naccept-flake-config = true'
const CLOSURE_TOP_COUNT = 20
const EXPECTED_GUEST_PACKAGES = 7

export async function guestImage(source: Directory, requestedArch: string): Promise<Directory> {
  const engineMachine = (await dag.container().from(NIX_IMAGE).withExec(['uname', '-m']).stdout()).trim()
  const arch = selectGuestArchitecture(requestedArch, engineMachine)
  return dag.container()
    .from(NIX_IMAGE)
    .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: GUEST_SOURCE }))
    .withWorkdir('/src')
    .withEnvVariable('NIX_CONFIG', NIX_CONFIG)
    .withExec(['sh', '-ec', `image=$(nix build --no-link --print-out-paths .#packages.${arch}.agent-guest-image)
      nix build --rebuild --no-link .#packages.${arch}.agent-guest-image
      python=$(nix build --no-link --print-out-paths .#packages.${arch}.guest-image-report-python)
      mkdir -p /guest-image
      cp "$image/kernel" "$image/rootfs.img.gz" "$image/manifest.json" /guest-image/
      "$python/bin/python3" - "$image" '${CLOSURE_TOP_COUNT}' '${EXPECTED_GUEST_PACKAGES}' <<'PY' > /guest-image/size-report.json
import json
import pathlib
import subprocess
import sys

image = pathlib.Path(sys.argv[1])
limit = int(sys.argv[2])
expected_packages = int(sys.argv[3])
manifest = json.loads((image / 'manifest.json').read_text())
roots = [package['storePath'] for package in manifest['packages']]
if len(roots) != expected_packages:
    raise SystemExit(f'expected {expected_packages} guest packages, found {len(roots)}')
result = subprocess.run(['nix', 'path-info', '-rS', '--json', *roots], check=True, capture_output=True, text=True)
members = [{'storePath': path, 'narBytes': details['narSize'], 'closureBytes': details['closureSize']}
           for path, details in json.loads(result.stdout).items()]
if not members:
    raise SystemExit('empty guest closure')
report = json.loads((image / 'size-report.json').read_text())
report['arch'] = manifest['arch']
report['closureMembers'] = len(members)
report['closureNarBytes'] = sum(member['narBytes'] for member in members)
report['topContributors'] = sorted(members, key=lambda member: member['narBytes'], reverse=True)[:limit]
print(json.dumps(report, sort_keys=True, indent=2))
PY
      cat /guest-image/size-report.json`])
    .directory('/guest-image')
}
