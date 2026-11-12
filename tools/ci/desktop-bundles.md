# Desktop bundles

Targets: macOS `aarch64-apple-darwin` (`.app.zip`, `.dmg`), Linux
`x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` (AppImage, `.deb`).

The desktop workflow uses `arc-next-git-gui` for all three jobs. Linux x86_64
builds on the build-host Dagger engine; Linux and macOS aarch64 build on the MacBook
engine. The release job also runs on `arc-next-git-gui`.
The two MacBook engine producer jobs share a GitHub concurrency group.

Publish the macOS SDK once on the Mac with `make macos-sdk-publish`. Pin the
printed manifest digest in `tools/ci/macos-sdk.digest`. CI refuses the
`sha256:pending` placeholder. The SDK and all three bundles travel through
`registry.example`; each pull checks its manifest and blob
digests. Bundle tags use `<GITHUB_SHA>-<target>`; the release job fetches by tag.

`Ci.tauriMacosReleaseBundle` signs the app with pinned `rcodesign` when
`APPLE_CERTIFICATE` and `APPLE_CERTIFICATE_PASSWORD` are configured. When
`APPLE_APP_STORE_CONNECT_API_KEY` is also configured, it submits and staples
the DMG. `signing.txt` contains `unsigned`, `signed`, or `notarized`.
The release job requires `notarized`, matching source revisions, and valid
checksums before it creates a draft GitHub Release. The package validator
checks the final app archive's signed code, sealed resources, and ticket header.
It verifies the DMG's signed data and trailer against its trusted CMS signature
and checks the stapled ticket header. Apple issues both tickets during the
producer's successful notarization and stapling steps.

The macOS app launch smoke and native git-engine tests are deferred to
NGG-2071. Linux bundles retain the Dagger smoke tests.

## GPUI macOS binary (NGG-2279)

The `macos` job also runs `Ci.gpuiMacosReleaseBinary` after the Tauri bundle,
on the same MacBook engine with the same pinned SDK. It builds
`cargo zigbuild --locked --release -p gitvane-gpui --target aarch64-apple-darwin
--features runtime-shaders` and returns `gitvane-gpui`, `gitvane-gpui.sha256`,
`build-metadata.json` (source revision, target, features, toolchain) and
`source-revision.txt`. The directory is published to
`gitvane-bundles` under `<GITHUB_SHA>-gpui-aarch64-apple-darwin`.

Fetch both artifacts of one commit for the NGG-2276 cold-start comparison:

```
python3 tools/ci/macos_sdk_artifact.py fetch --repository gitvane-bundles --tag "$SHA-gpui-aarch64-apple-darwin" --directory dist/gpui-macos
python3 tools/ci/macos_sdk_artifact.py fetch --repository gitvane-bundles --tag "$SHA-aarch64-apple-darwin" --directory dist/bundle
(cd dist/gpui-macos && shasum -a 256 -c gitvane-gpui.sha256)
```

Both directories carry `source-revision.txt`; they must match `$SHA`.
The Tauri app is `dist/bundle/*.app` (executable `Contents/MacOS/ngg`).

Build it from a desk with `make gpui-macos-binary` (clean tree; `MACOS_SDK`
or `xcrun` supplies the SDK directory); the result lands in `dist/gpui-macos`.

Caveat: the cross-build has no Xcode, so Metal shaders are not precompiled.
`runtime-shaders` forwards to the vendored GPUI `runtime_shaders` feature and
compiles the shaders when the first window is created. A GPUI cold start
measured from this binary includes that compile; record it with the result.

## GPUI Linux (NGG-2540)

On x86_64 Linux with Nix, from a checkout or without one:

```
nix run .#gitvane-gpui
nix run git+ssh://<remote>/next-git-gui#gitvane-gpui
```

The package builds `gitvane-gpui` in release mode with `runtime-shaders` and the
flake's pinned Rust toolchain. The binary's RUNPATH carries the libraries GPUI
loads (Vulkan loader, libglvnd, Wayland, X11/XCB, xkbcommon, fontconfig,
freetype) and `/run/opengl-driver/lib`; no `LD_LIBRARY_PATH` is exported. On a
host without `/run/opengl-driver` (Ubuntu) the wrapper points the Vulkan ICD,
EGL vendor and DRI lookups at the Nix Mesa (lavapipe and llvmpipe are the
software fallback) unless the caller already set `VK_DRIVER_FILES`,
`__EGL_VENDOR_LIBRARY_FILENAMES` or `LIBGL_DRIVERS_PATH`.

The `linux` job for `x86_64-unknown-linux-gnu` also runs
`Ci.gpuiLinuxReleaseBinary` (`make gpui-linux-binary` from a desk, clean tree,
result in `dist/gpui-linux`) and publishes `gitvane-gpui`, `gitvane-gpui.sha256`,
`build-metadata.json` and `source-revision.txt` to `gitvane-bundles` under
`<GITHUB_SHA>-gpui-x86_64-unknown-linux-gnu`.
