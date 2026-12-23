import { Directory, type Platform, dag } from '@dagger.io/dagger'
import { GUEST_ARCHITECTURES, selectGuestArchitecture } from './guest_arch.js'
import { NIX_CONFIG, NIX_IMAGE } from './sidecar_bundle.js'

const NIX_PACKAGES = ['gitvane-daemon', 'gitvane-gpui', 'webview-wpe']
const WPEWEBKIT_PACKAGE = 'wpewebkit'
const WPEWEBKIT_SOURCE = ['flake.nix', 'flake.lock', 'nix/wpewebkit.nix']
const WPEWEBKIT_DEPENDANTS = ['webview-wpe']
const LISTING_LINE_CAP = 200
const NIX_TESTS = 'nix/tests'
const NIX_TEST_SOURCE = ['flake.nix', 'flake.lock', 'LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', '.cargo/**', 'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'crates/**', 'vendor/**', 'nix/**', 'packaging/**']
const NIX_TEST_PYTHON = 'nixpkgs#python3'
const NIX_TEST_DISCOVERY = `import unittest; suite = unittest.defaultTestLoader.discover('${NIX_TESTS}'); assert suite.countTestCases() > 0, 'no nix tests discovered'`

export class NixPackageRefusal extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'NixPackageRefusal'
  }
}

export async function nixPackage(source: Directory, packageName: string, requestedArch: string): Promise<string> {
  if (!NIX_PACKAGES.includes(packageName)) {
    throw new NixPackageRefusal(`unsupported nix package: ${packageName}`)
  }
  const arch = selectGuestArchitecture(requestedArch, await dag.defaultPlatform())
  const nix = dag.container({ platform: GUEST_ARCHITECTURES[arch] as Platform })
    .from(NIX_IMAGE)
    .withEnvVariable('NIX_CONFIG', NIX_CONFIG)
  const prepared = WPEWEBKIT_DEPENDANTS.includes(packageName)
    ? nix
      .withDirectory('/wpewebkit', dag.directory().withDirectory('/', source, { include: WPEWEBKIT_SOURCE }))
      .withExec(['nix', 'build', '--print-build-logs', '--no-link', `path:/wpewebkit#packages.${arch}.${WPEWEBKIT_PACKAGE}`])
    : nix
  return prepared
    .withMountedDirectory('/src', source)
    .withWorkdir('/src')
    .withExec(['sh', '-ec', `output=$(nix build --print-build-logs --no-link --print-out-paths ".#packages.${arch}.${packageName}")
      ls -R "$output" | head -n ${LISTING_LINE_CAP}`])
    .stdout()
}

export async function nixTests(source: Directory, requestedArch: string): Promise<string> {
  const arch = selectGuestArchitecture(requestedArch, await dag.defaultPlatform())
  return dag.container({ platform: GUEST_ARCHITECTURES[arch] as Platform })
    .from(NIX_IMAGE)
    .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: NIX_TEST_SOURCE }))
    .withWorkdir('/src')
    .withEnvVariable('NIX_CONFIG', NIX_CONFIG)
    .withExec(['nix', 'run', '--inputs-from', '.', NIX_TEST_PYTHON, '--', '-c', NIX_TEST_DISCOVERY])
    .withExec(['nix', 'run', '--inputs-from', '.', NIX_TEST_PYTHON, '--', '-m', 'unittest', 'discover', '-s', NIX_TESTS])
    .stdout()
}
