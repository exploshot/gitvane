# Guest layer device contract

The base artifact contains `kernel`, `rootfs.squashfs`, `manifest.json`, and `size-report.json`. The kernel boots the SquashFS base directly from `/dev/vda`. `/dev/vdb` is the writable scratch disk.

Each optional artifact contains `layer.squashfs`, `manifest.json`, and `size-report.json`. The base manifest's `layerDevices` and `layers` entries define the device, mount point, version, SHA-256 digest, and byte sizes:

| Device | Layer | Guest mount point |
| --- | --- | --- |
| `/dev/vdc` | `codex` | `/run/gitvane/layers/codex` |
| `/dev/vdd` | `claude-code` | `/run/gitvane/layers/claude-code` |
| `/dev/vde` | `rust-toolchain` | `/run/gitvane/layers/rust-toolchain` |

The attachment contract requires the host to verify each digest and map each disk read-only. A trailing device may be absent. To keep later layers on their assigned devices, the host attaches the verified base SquashFS read-only in each missing earlier slot. Init mounts each present disk as SquashFS and exposes its `/nix/store` entries through the scratch-backed store overlay. Base command links point into the layer mount points; layer links point to package paths inside the mounted store. The base image contains no optional package store paths. A command supplied by an absent layer receives the task service's `UNA1` reply, which the host maps to `GuestLayerUnavailable`.
