import { Container, Directory, type Platform, dag } from '@dagger.io/dagger'
import { GUEST_ARCHITECTURES, type GuestArchitecture, selectGuestArchitecture } from './guest_arch.js'
import {
  NIX_CACHE_ARCHITECTURE, NIX_CACHE_MISSING, NIX_PACKAGES, NixPackageRefusal, WPEWEBKIT_DEPENDANTS,
  WPEWEBKIT_PACKAGE, nixCacheSettings,
} from './nix_package_rules.js'
import { NIX_CONFIG, NIX_IMAGE } from './sidecar_bundle.js'

const WPEWEBKIT_SOURCE = ['flake.nix', 'flake.lock', 'nix/wpewebkit.nix']
const BUILD_JOB_KIB = 2 * 1024 * 1024
const BUILD_CORES = `cores=$(nproc)
while read -r key kib _; do
  if [ "$key" = MemTotal: ] && [ $((kib / ${BUILD_JOB_KIB})) -lt "$cores" ]; then cores=$((kib / ${BUILD_JOB_KIB})); fi
done < /proc/meminfo`
const BUILT_PACKAGES = '/built-packages'
const BUILT_PACKAGES_VOLUME = 'ngg-nix-built-packages'
const LISTING_LINE_CAP = 200
const NIX_TESTS = 'nix/tests'
const NIX_TEST_SOURCE = ['flake.nix', 'flake.lock', 'LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', '.cargo/**', 'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'crates/**', 'vendor/**', 'nix/**', 'packaging/**']
const NIX_TEST_PYTHON = 'nixpkgs#python3'
const NIX_TEST_DISCOVERY = `import unittest; suite = unittest.defaultTestLoader.discover('${NIX_TESTS}'); assert suite.countTestCases() > 0, 'no nix tests discovered'`
const CACHE_FETCH_TIME_VARIABLE = 'NIX_CACHE_FETCH_AT'
const CACHE_MISS = 'the page view engine is not in the Nix cache; unset GITVANE_NIX_CACHE_URL to build it from source'

function withWpewebkitSource(container: Container, source: Directory): Container {
  return container.withDirectory('/wpewebkit', dag.directory().withDirectory('/', source, { include: WPEWEBKIT_SOURCE }))
}

function nixContainer(arch: GuestArchitecture, config: string = NIX_CONFIG): Container {
  return dag.container({ platform: GUEST_ARCHITECTURES[arch] as Platform })
    .from(NIX_IMAGE)
    .withEnvVariable('NIX_CONFIG', config)
}

function wpewebkitInstallable(arch: GuestArchitecture): string {
  return `path:/wpewebkit#packages.${arch}.${WPEWEBKIT_PACKAGE}`
}

function fetchScript(arch: GuestArchitecture): string {
  return `nix build --max-jobs 0 --print-build-logs --no-link --print-out-paths "${wpewebkitInstallable(arch)}^*" \\
  || { echo '${CACHE_MISS}' >&2; exit 1; }`
}

function withBuiltWpewebkit(container: Container, arch: GuestArchitecture): Container {
  const installable = wpewebkitInstallable(arch)
  const step = (script: string): string[] => ['sh', '-eo', 'pipefail', '-c', script]
  return container
    .withExec(step(`nix build --print-build-logs --no-link "${installable}.inputDerivation"`))
    .withExec(step(`${BUILD_CORES}
nix build --print-build-logs --no-link --cores "$cores" "${installable}^*"`))
    .withExec(step(`nix build --no-link --print-out-paths "${installable}^*" \
  | xargs nix copy --to "file://${BUILT_PACKAGES}?compression=zstd"`))
}

function preparedPackageContainer(source: Directory, packageName: string, arch: GuestArchitecture, cache: string): Container {
  if (!WPEWEBKIT_DEPENDANTS.includes(packageName)) {
    return nixContainer(arch).withMountedDirectory('/src', source).withWorkdir('/src')
  }
  const config = `${NIX_CONFIG}\nextra-substituters = file://${BUILT_PACKAGES}?trusted=1${nixCacheSettings(cache)}`
  const nix = withWpewebkitSource(nixContainer(arch, config), source)
    .withMountedCache(BUILT_PACKAGES, dag.cacheVolume(`${BUILT_PACKAGES_VOLUME}-${arch}`))
  const prepared = cache !== '' && arch === NIX_CACHE_ARCHITECTURE
    ? nix.withExec(['sh', '-eo', 'pipefail', '-c', fetchScript(arch)])
    : withBuiltWpewebkit(nix, arch)
  return prepared.withMountedDirectory('/src', source).withWorkdir('/src')
}

export async function nixCacheFetch(source: Directory, cache: string): Promise<string> {
  if (cache === '') throw new NixPackageRefusal(NIX_CACHE_MISSING)
  const arch = NIX_CACHE_ARCHITECTURE
  return withWpewebkitSource(nixContainer(arch, `${NIX_CONFIG}${nixCacheSettings(cache)}`), source)
    .withEnvVariable(CACHE_FETCH_TIME_VARIABLE, new Date().toISOString())
    .withExec(['sh', '-eo', 'pipefail', '-c', fetchScript(arch)])
    .stdout()
}

export async function nixPackage(source: Directory, packageName: string, requestedArch: string, cache: string): Promise<string> {
  if (!NIX_PACKAGES.includes(packageName)) {
    throw new NixPackageRefusal(`unsupported nix package: ${packageName}`)
  }
  const arch = selectGuestArchitecture(requestedArch, await dag.defaultPlatform())
  return preparedPackageContainer(source, packageName, arch, cache)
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
