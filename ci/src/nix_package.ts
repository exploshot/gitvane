import { Directory, type Platform, dag } from '@dagger.io/dagger'
import { GUEST_ARCHITECTURES, selectGuestArchitecture } from './guest_arch.js'
import { NIX_CONFIG, NIX_IMAGE } from './sidecar_bundle.js'

const NIX_PACKAGES = ['gitvane-daemon', 'gitvane-gpui']
const LISTING_LINE_CAP = 200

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
  return dag.container({ platform: GUEST_ARCHITECTURES[arch] as Platform })
    .from(NIX_IMAGE)
    .withMountedDirectory('/src', source)
    .withWorkdir('/src')
    .withEnvVariable('NIX_CONFIG', NIX_CONFIG)
    .withExec(['sh', '-ec', `output=$(nix build --print-build-logs --no-link --print-out-paths ".#packages.${arch}.${packageName}")
      ls -R "$output" | head -n ${LISTING_LINE_CAP}`])
    .stdout()
}
