# Desktop bundles

Targets: macOS `aarch64-apple-darwin` (`.app.zip`, `.dmg`), Linux
`x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` (AppImage, `.deb`).

The desktop workflow uses `arc-next-git-gui` for all four jobs. Linux x86_64
builds on the build-host Dagger engine; Linux and macOS aarch64 build on the MacBook
engine. The release job also runs on `arc-next-git-gui`.
The two MacBook engine producer jobs share a GitHub concurrency group.

Publish the macOS SDK once on the Mac with `make macos-sdk-publish`. Pin the
printed manifest digest in `tools/ci/macos-sdk.digest`. CI refuses the
`sha256:pending` placeholder. The SDK and all three bundles travel through
`registry.example`; each pull checks its manifest and blob
digests. Bundle tags use `<GITHUB_SHA>-<target>`. Each producer passes its
manifest digest through a job output; the release job fetches by those digests.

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
