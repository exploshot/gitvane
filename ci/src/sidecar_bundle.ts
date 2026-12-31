import { Directory, type Platform, dag } from '@dagger.io/dagger'
import { GUEST_ARCHITECTURES, selectGuestArchitecture } from './guest_arch.js'

export const NIX_IMAGE = 'nixos/nix:2.31.2@sha256:29fc5fe207f159ceb0143c25c19c774062fee02ce5eda118f3067547b3054894'
const SIDECAR_SOURCE = ['flake.nix', 'flake.lock', 'rust-toolchain.toml', 'nix/**']
export const NIX_CONFIG = 'experimental-features = nix-command flakes\nsandbox = false\nfilter-syscalls = false\naccept-flake-config = true'

export async function sidecarBundle(source: Directory, requestedArch: string, reproduce: boolean = true): Promise<Directory> {
  const arch = selectGuestArchitecture(requestedArch, await dag.defaultPlatform())
  return dag.container({ platform: GUEST_ARCHITECTURES[arch] as Platform })
    .from(NIX_IMAGE)
    .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: SIDECAR_SOURCE }))
    .withWorkdir('/src')
    .withEnvVariable('NIX_CONFIG', NIX_CONFIG)
    .withExec(['sh', '-ec', `set -eu
      mkdir -p /sidecars
      for name in cloud-hypervisor virtiofsd; do
        output=$(nix build --print-build-logs --no-link --print-out-paths ".#packages.${arch}.$name-sidecar")
        ${reproduce ? 'nix build --print-build-logs --rebuild --no-link ".#packages.${arch}.$name-sidecar"' : ':'}
        cp "$output/bin/$name" "/sidecars/$name"
        chmod 0755 "/sidecars/$name"
        mkdir -p /sidecars/licenses
        cp -r --no-preserve=mode "$output/share/licenses/$name" /sidecars/licenses/
      done
      cloud_version=$(nix eval --raw ".#packages.${arch}.cloud-hypervisor-sidecar.version")
      virtio_version=$(nix eval --raw ".#packages.${arch}.virtiofsd-sidecar.version")
      cloud_length=$(wc -c < /sidecars/cloud-hypervisor | tr -d ' ')
      virtio_length=$(wc -c < /sidecars/virtiofsd | tr -d ' ')
      cloud_sha=$(sha256sum /sidecars/cloud-hypervisor | cut -d ' ' -f 1)
      virtio_sha=$(sha256sum /sidecars/virtiofsd | cut -d ' ' -f 1)
      printf '{"schemaVersion":1,"arch":"%s","binaries":[{"name":"cloud-hypervisor","version":"%s","byteLength":%s,"sha256":"%s"},{"name":"virtiofsd","version":"%s","byteLength":%s,"sha256":"%s"}]}\\n' '${arch}' "$cloud_version" "$cloud_length" "$cloud_sha" "$virtio_version" "$virtio_length" "$virtio_sha" > /sidecars/manifest.json`])
    .directory('/sidecars')
}
