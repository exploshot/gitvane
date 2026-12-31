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
| `/dev/vdi` | Claude Code or Antigravity, raw file from the host | read by the launcher in the layer of that tool |
| `/dev/vdj` | account disk of one tool, writable ext4 | `/run/gitvane/claude`, `/run/gitvane/codex` or `/run/gitvane/antigravity-home`, in the task of that tool only |

The `claude-code` and `antigravity` layers hold only a launcher, because Anthropic and Google do not allow redistributing their programs. It copies the program from `/dev/vdi`, which the host supplies from the publisher's own download with a pinned hash, to the scratch disk and starts it unmodified. The base image links the glibc loader at its standard path so that it can start.

`/dev/vdj` exists only when a person signed the tool in inside the machine. `accountDisk` in the base manifest is the version of this contract. The disk is formatted at first boot, locked against every other user, and mounted by the task service only in the mount namespace of a `/bin/claude`, `/bin/codex` or `/bin/agy` task. That task starts through `account-launch.py`, which first deletes everything on the disk except the credential the tool wrote itself (`.credentials.json`, `auth.json`, Antigravity's token and its `-session` marker) and its session files, then sets the environment and starts the program. Without the disk, as with an API key, Claude Code and Codex start directly. Antigravity still starts through `account-launch.py`, which writes `modelProvider` to its settings when the task carries `GEMINI_API_KEY`; the value there is a placeholder, and `keyedPrograms` in the base manifest is the version of this contract.

The launcher points the program at the tunnel port of `gitvane-egress` and at the public certificate roots, so the program speaks TLS with its publisher itself. The guest passes each `CONNECT` on port 443 to the host, which admits only the exact hosts listed in `crates/providers/src/egress.rs`. GitVane sees the host name, not the content.

`claude auth login` and `codex login --device-auth` run in a pseudo-terminal. The launcher passes their text on without escape sequences and hands a pasted code to the program. It keeps the code nowhere and masks it in the output.

Codex starts commands for the model, so its launcher sets a permission profile that denies `auth.json` and `sessions`. The profile only reads unless the host sends `GITVANE_CODEX_FILES=write`; without it web search is off too. Before every run it has the installed Codex enforce the same profile on a throwaway folder and refuses the run when the sandboxed command reaches a marker there directly, through a link, `..` or `/proc`.

The attachment contract requires the host to verify each digest and map each disk read-only. A trailing device may be absent. To keep later layers on their assigned devices, the host attaches the verified base SquashFS read-only in each missing earlier slot. Init mounts each present disk as SquashFS and exposes its `/nix/store` entries through the scratch-backed store overlay. Base command links point into the layer mount points; layer links point to package paths inside the mounted store. The base image contains no optional package store paths. A command supplied by an absent layer receives the task service's `UNA1` reply, which the host maps to `GuestLayerUnavailable`.

The base manifest lists `nix-builder` in `layerDevices` and declares `/dev/vdg` separately as `userLayerDevice`. A user layer is local, unverified, and excluded from the signed artifact set. The host checks its local digest before every attach. Init mounts it read-only with `nosuid,nodev`, exposes store entries only when no base or signed layer entry exists, and searches `/bin` before its command links.

`/bin/gitvane-layer-build --name NAME --nixpkgs-revision REVISION --packages ATTR,ATTR` builds package attributes from the base-pinned nixpkgs source. `--flake-ref nixpkgs#ATTR` is accepted in place of `--packages`. The builder writes `layer.squashfs` and `manifest.json` to a private `/worktree` share supplied by the host. The manifest records its digest, byte sizes, package paths, and `nixpkgsRevision`; the layer remains unverified. The builder uses the guest's allowlisted cache proxy for `cache.nixos.org` and can fail when a cache object exceeds the egress response limit.
