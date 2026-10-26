# Development guest images

Set `GUEST_IMAGE_DEV_REGISTRY` to the private registry origin in gitignored `.env.guest-registry`.
The value has no default. The publisher and dev installer use HTTPS and never publish to GHCR.

1. `make guest-image GUEST_IMAGE_ARCH=x86_64-linux` and `make guest-image GUEST_IMAGE_ARCH=aarch64-linux`
2. `make guest-image-dev-publish GUEST_IMAGE_ARCH=<arch>`
3. `make guest-image-dev-install GUEST_IMAGE_ARCH=<arch> GUEST_IMAGE_ARTIFACT=base`, then repeat for needed layers.
4. `GITVANE_DEV_GUEST_IMAGE_PINS=dist/guest-images/<arch>/dev-pins.txt pnpm dev:mcp`

The publisher requires both image directories and writes ten pins to the selected architecture's
`dev-pins.txt`. The debug build embeds these pins without changing the tracked pins file. The GUI and
daemon fetch subsequent layers from the pinned dev registry. Release builds embed the committed
GHCR pins and the installer defaults to keyless GitHub OIDC verification. The dev installer uses
the registry named by `GUEST_IMAGE_DEV_REGISTRY`, skips cosign, and checks all pinned digests.
