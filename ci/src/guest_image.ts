import { Directory, dag } from '@dagger.io/dagger'
import { selectGuestArchitecture } from './guest_arch.js'

const NIX_IMAGE = 'nixos/nix:2.31.2@sha256:29fc5fe207f159ceb0143c25c19c774062fee02ce5eda118f3067547b3054894'
const GUEST_SOURCE = ['flake.nix', 'flake.lock', 'nix/**']
const NIX_CONFIG = 'experimental-features = nix-command flakes\nsandbox = false\naccept-flake-config = true'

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
      mkdir -p /guest-image
      cp "$image/kernel" "$image/rootfs.img" "$image/manifest.json" /guest-image/`])
    .directory('/guest-image')
}
