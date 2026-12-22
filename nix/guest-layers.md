# Guest layer device contract

The base artifact contains `kernel`, `rootfs.squashfs`, `manifest.json`, and `size-report.json`. The kernel boots the SquashFS base directly from `/dev/vda`. `/dev/vdb` is the writable scratch disk.

Each optional artifact contains `layer.squashfs`, `manifest.json`, and `size-report.json`. The base manifest's `layerDevices` and `layers` entries define the device, mount point, version, SHA-256 digest, and byte sizes:

| Device | Layer | Guest mount point |
| --- | --- | --- |
| `/dev/vdc` | `codex` | `/run/gitvane/layers/codex` |
| `/dev/vdd` | `claude-code` | `/run/gitvane/layers/claude-code` |
| `/dev/vde` | `rust-toolchain` | `/run/gitvane/layers/rust-toolchain` |
| `/dev/vdf` | `nix-builder` | `/run/gitvane/layers/nix-builder` |
| `/dev/vdg` | user layer | `/run/gitvane/layers/user` |
| `/dev/vdh` | `antigravity` | `/run/gitvane/layers/antigravity` |

The `antigravity` layer holds only the `/bin/agy` launcher, because Google's terms do not allow redistributing the Antigravity CLI. The launcher runs `/run/gitvane/antigravity/antigravity`, which the host has to supply from Google's own download with a pinned hash (NGG-4350); nothing supplies it yet. The base image links the glibc loader at its standard path so the unmodified binary can start.

The attachment contract requires the host to verify each digest and map each disk read-only. A trailing device may be absent. To keep later layers on their assigned devices, the host attaches the verified base SquashFS read-only in each missing earlier slot. Init mounts each present disk as SquashFS and exposes its `/nix/store` entries through the scratch-backed store overlay. Base command links point into the layer mount points; layer links point to package paths inside the mounted store. The base image contains no optional package store paths. A command supplied by an absent layer receives the task service's `UNA1` reply, which the host maps to `GuestLayerUnavailable`.

The base manifest lists `nix-builder` in `layerDevices` and declares `/dev/vdg` separately as `userLayerDevice`. A user layer is local, unverified, and excluded from the signed artifact set. The host checks its local digest before every attach. Init mounts it read-only with `nosuid,nodev`, exposes store entries only when no base or signed layer entry exists, and searches `/bin` before its command links.

`/bin/gitvane-layer-build --name NAME --nixpkgs-revision REVISION --packages ATTR,ATTR` builds package attributes from the base-pinned nixpkgs source. `--flake-ref nixpkgs#ATTR` is accepted in place of `--packages`. The builder writes `layer.squashfs` and `manifest.json` to a private `/worktree` share supplied by the host. The manifest records its digest, byte sizes, package paths, and `nixpkgsRevision`; the layer remains unverified. The builder uses the guest's allowlisted cache proxy for `cache.nixos.org` and can fail when a cache object exceeds the egress response limit.
