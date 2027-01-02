import { CacheSharingMode, Container, Directory, File, Secret, type Platform, argument, dag, func, object } from '@dagger.io/dagger'
import { failureSessionProbe, inspectFailureSessionProbe } from './failure-probe.js'
import { guestImage, guestImageSources } from './guest_image.js'
import { nixCacheFetch, nixPackage, nixTests } from './nix_package.js'
import { NIX_CACHE_ARCHITECTURE } from './nix_package_rules.js'
import { sidecarBundle } from './sidecar_bundle.js'
import { debVersion, requireReleaseTag } from './deb-version.js'
import { AUTO_SIZING, sizeGate, sizePackageTestJobs, sizeHeavyRustcThreads, sizeReleaseBuild, sizePackageTestThreads, sizeRustTestThreads, sizeRustcTokens, sizeTestWorkers, type EngineCapacity, type ReleaseSizing } from './resource-sizing.js'
import { ADMISSION_LANE_NAMES, MACOS_CLIPPY_LANE, CARGO_LANE_NAMES, FAST_VERIFY_LANE_NAMES, LIGHT_LANE_NAMES, RUST_LANE, VERIFY_LANE_NAMES, selectLanes } from './verify-lane-names.js'
import { DEFAULT_VERIFY_MINUTES, VERIFY_TIMEOUT_MS, limitConcurrency, outsideTimeoutMs, verifyLanes, verifyTimeoutMs } from './verify-lanes.js'
import shardPaths from './sharded_cargo_paths.json' with { type: 'json' }

const PYTHON_IMAGE = 'python:3.13-trixie'
const E2E_SOURCE = 'tools/e2e'
const E2E_CA_PATH = '/run/secrets/incus-ca.pem'
const E2E_CERT_PATH = '/run/secrets/incus-client.crt'
const E2E_KEY_PATH = '/run/secrets/incus-client.key'
const E2E_PUBLIC_KEY_PATH = '/run/gitvane/e2e.pub'
const E2E_INCUS_PROJECT = 'default'
const RUST_TOOLCHAIN = '1.98.0'
const RUST_IMAGE = `rust:${RUST_TOOLCHAIN}-bookworm`
const MOLD_PACKAGE = 'mold=1.10.1+dfsg-1'
const GPUI_LINUX_PACKAGES = ['libxkbcommon-dev', 'libxkbcommon-x11-dev', 'libwayland-dev', 'libxcb1-dev', 'libx11-dev', 'libx11-xcb-dev', 'libvulkan-dev', 'libfontconfig-dev', 'libfreetype-dev', 'libasound2-dev']
const GIT_CREDENTIAL_VERSION = '2.41.0'
const GIT_CREDENTIAL_SOURCE = `https://www.kernel.org/pub/software/scm/git/git-${GIT_CREDENTIAL_VERSION}.tar.gz`
const GIT_CREDENTIAL_SHA256 = 'c4a6a3dd1827895a80cbd824e14d94811796ae54037549e0da93f7b84cb45b9f'
const GIT_CREDENTIAL_ARCHIVE = `/tmp/git-${GIT_CREDENTIAL_VERSION}.tar.gz`
const GIT_CREDENTIAL_PREFIX = `/opt/git-${GIT_CREDENTIAL_VERSION}`
const GIT_CREDENTIAL_TEST = 'git_config_credentials'
const TOOLCHAIN_PATH = '/toolchain'
const TOOLCHAIN_FILE = 'rust-toolchain.toml'
const CLI_MACOS_TARGET = 'aarch64-apple-darwin'
const CLI_MACOS_ZIG_TARGET = 'aarch64-macos-none'
const CLI_MACOS_ZIG_CC = '/opt/zig/zigcc-macos'
const CLI_LINUX_ARCHITECTURES: Record<string, string | undefined> = { 'x86_64-unknown-linux-gnu': 'x86-64', 'aarch64-unknown-linux-gnu': 'ARM aarch64', 'x86_64-unknown-linux-musl': 'x86-64', 'aarch64-unknown-linux-musl': 'ARM aarch64' }
const CLI_LINUX_TARGET_UNSUPPORTED = 'Linux gv builds support only x86_64/aarch64 unknown-linux-gnu or unknown-linux-musl targets'
const CLI_PACKAGE = 'gitvane-cli'
const CLI_BINARY = 'gv'
const CLI_MACOS_CROSS_FEATURE = `${CLI_PACKAGE}/macos-cross`
const CLI_MUSL_CROSS_FEATURE = `${CLI_PACKAGE}/musl-cross`
const CLI_MUSL_STATIC_LINK = '(statically linked|static-pie linked)'
const CLI_ZIGBUILD_VERSION = '0.23.3'
const CARGO_DENY_VERSION = '0.19.9'
const CARGO_DENY_INSTALL_JOBS = '2'
const CLI_ZIG_VERSION = '0.16.0'
const MACOS_DEPLOYMENT_TARGET = '13.0'
const MACOS_EXPERIMENTAL_TARGET = CLI_MACOS_TARGET
const MACOS_SOURCE_REVISION_FILE = 'source-revision.txt'
const GPUI_PACKAGE = 'gitvane-gpui'
const GPUI_PROFILE = 'release'
const APP_ID = 'dev.gitvane.app'
const MACOS_APP_BUNDLE = 'GitVane.app'
const MACOS_APP_CONTENTS = `${MACOS_APP_BUNDLE}/Contents`
const LINUX_SHARE_DIRECTORY = 'share'
const ICON_SOURCE_DIRECTORY = 'packaging/icons'
const LINUX_ICON_SIZES: Record<string, string> = { '32x32': '32x32.png', '128x128': '128x128.png', '256x256': '128x128@2x.png' }
const GPUI_FEATURES = ['runtime-shaders']
const GPUI_MACOS_OUTPUT = '/gpui-macos-output'
const GPUI_CLI_DIRECTORY = 'cli'
const GPUI_LINUX_TARGET = 'x86_64-unknown-linux-gnu'
const GPUI_LINUX_OUTPUT = '/gpui-linux-output'
const GPUI_LINUX_HOST_MISMATCH = 'gpui-linux-release-binary requires an x86_64 Linux engine host'
const DEB_IMAGE = 'ubuntu:24.04'
const GPUI_DEB_ARCHITECTURE = 'amd64'
const GPUI_DEB_DEPENDS = 'ca-certificates, openssh-client, xdg-utils, libfontconfig1, libfreetype6, libasound2t64 | libasound2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libvulkan1, libx11-xcb1, libxcb1, libegl1, libgl1, libssl3t64 | libssl3, zlib1g'
const GPUI_DEB_SMOKE_TIMEOUT_SECONDS = 15
const TIMEOUT_EXPIRED_EXIT_STATUS = 124
const PANIC_MARKER = 'panicked'
const GPUI_DEB_CONFLICTS = 'gv'
const FIRST_PACKAGE_VERSION = '0.1.0'
const DEB_MAINTAINER_SCRIPTS = ['preinst', 'postinst', 'prerm']
const APPARMOR_PROFILE = '/etc/apparmor.d/gitvane'
const EARLIER_PROFILE_MARKER = 'profile written by hand'
const CLI_LINUX_ARCHIVE = 'gitvane-cli-linux-x86_64.tar.gz'
const APP_LINUX_ARCHIVE = 'gitvane-linux-x86_64.tar.gz'
const STATIC_CLI_STEP = 'static-cli'
const SIDECAR_STEP = 'sidecars'
const SIDECAR_ARCHITECTURE = 'x86_64-linux'
const SIDECAR_PROGRAMS = ['cloud-hypervisor', 'virtiofsd']
const SIDECAR_PART = 'sidecars'
const SIDECAR_INSTALL_DIRECTORY = 'lib/GitVane/sidecars'
const daemonSmoke = (prefix: string): string => `${prefix}/${LINUX_DAEMON_INSTALL_DIRECTORY}/${DAEMON_BINARY} --probe`
const sidecarSmoke = (prefix: string): string => [
  `cd ${prefix}/${SIDECAR_INSTALL_DIRECTORY}`,
  `test "$(stat -c %u:%a . manifest.json ${SIDECAR_PROGRAMS.join(' ')} | tr '\\n' ' ')" = '0:755 0:644 0:755 0:755 '`,
  `for name in ${SIDECAR_PROGRAMS.join(' ')}; do grep -F "$(sha256sum $name | cut -d ' ' -f 1)" manifest.json; ./$name --version; done`,
  `cd /`,
].join('\n')
const APP_SMOKE_IMAGE = 'fedora:44'
const APP_SMOKE_PACKAGES = ['ca-certificates', 'openssh-clients', 'xdg-utils', 'fontconfig', 'freetype', 'libxkbcommon', 'libxkbcommon-x11', 'libwayland-client', 'vulkan-loader', 'libX11-xcb', 'libxcb', 'libglvnd-egl', 'libglvnd-glx', 'alsa-lib']
const CLI_SMOKE_FILE = 'probe.txt'
const CLI_SMOKE = [
  `HOME=$(mktemp -d); export HOME`,
  `gv --version`,
  `gv init "$HOME/repository"`,
  `: > "$HOME/repository/${CLI_SMOKE_FILE}"`,
  `cd "$HOME/repository"`,
  `gv status | grep -F ${CLI_SMOKE_FILE}`,
].join('\n')
const APP_SMOKE = [
  `HOME=$(mktemp -d); export HOME; unset DISPLAY WAYLAND_DISPLAY`,
  `status=0; timeout ${GPUI_DEB_SMOKE_TIMEOUT_SECONDS} ${GPUI_PACKAGE} > /dev/null 2> $HOME/stderr || status=$?`,
  `test $status -eq ${TIMEOUT_EXPIRED_EXIT_STATUS}`,
  `if grep -q '${PANIC_MARKER}' $HOME/stderr; then exit 1; fi`,
].join('\n')
const LINUX_REQUIREMENTS = [
  `glibc=$(objdump -T /app | grep -o 'GLIBC_[0-9][0-9.]*' | cut -d _ -f 2 | sort -V | tail -n 1)`,
  `test -n "$glibc"`,
  `{ echo "Oldest glibc: $glibc"; echo 'Linked libraries:'; objdump -p /app | awk '$1 == "NEEDED" { print $2 }' | sort; } > /system-requirements.txt`,
].join('\n')
const MACOS_CODESIGN_BUILDS: Record<string, { triple: string, sha256: string }> = {
  'linux/arm64': { triple: 'aarch64-unknown-linux-musl', sha256: '4af92c87ddf52f5f2d1258a3b4e56c7dcb8f1b2468df744976c5f139e031961f' },
  'linux/amd64': { triple: 'x86_64-unknown-linux-musl', sha256: 'dbe85cedd8ee4217b64e9a0e4c2aef92ab8bcaaa41f20bde99781ff02e600002' },
}
const MACOS_CODESIGN_PLATFORM_UNSUPPORTED = 'gpui-macos-bundle needs a linux/arm64 or linux/amd64 engine: no sha256 is pinned for other rcodesign builds'
const MACOS_CODESIGN_VERSION = '0.29.0'
const XORRISO_PACKAGE = 'xorriso=1.5.6-1.2+b1'
const DISK_IMAGE_TOOLS = ['gpui_macos_dmg.py', 'dmg_read.py']
const GPUI_METADATA_FILE = 'build-metadata.json'
const GPUI_CHECKSUM_FILE = `${GPUI_PACKAGE}.sha256`
const DAEMON_MACOS_TARGET = CLI_MACOS_TARGET
const DAEMON_BINARY = 'gitvane-daemon'
const DAEMON_PROBE_TIMEOUT_SECONDS = '15'
const SHIPPED_DAEMON_VARIABLE = 'GITVANE_SHIPPED_DAEMON'
const MUSL_DAEMON_TEST_DEBUG = '0'
const MUSL_DAEMON_TEST_STRIP = 'symbols'
const DAEMON_MACOS_OUTPUT = '/daemon-macos-output'
const MACOS_ARCHITECTURES: Record<string, string | undefined> = { 'aarch64-apple-darwin': '(arm64|aarch64)' }
const MACOS_TARGET_UNSUPPORTED = 'macOS builds support only aarch64-apple-darwin'
const STRUCTURAL_HELPER = 'gitvane-structural-helper'
const MACOS_APP_EXECUTABLES = [GPUI_PACKAGE, CLI_BINARY, STRUCTURAL_HELPER]
const CLI_SCHEMA_FILE = 'schema'
const CLI_SCHEMA_SOURCE = 'crates/store/src/engine/format.rs'
const CLI_SCHEMA_SOURCE_SED = 's/^pub const ENGINE_FORMAT: u32 = ([0-9]+);$/\\1/p'
const CLI_SCHEMA_SED = 's/.* schema ([0-9]+)[[:space:]]*$/\\1/p'
const SOURCE_REVISION_PATTERN = /^[0-9a-f]{40}$/
const BUILD_COMMIT_VARIABLE = 'GITVANE_BUILD_COMMIT'
const BUILD_COMMIT_LENGTH = 10
const RELEASE_TAG_VARIABLE = 'GITVANE_RELEASE_TAG'
const ACCOUNT_RELAY_URL_BUILD_VARIABLE = 'GITVANE_ACCOUNT_RELAY_URL_BUILD'
const SOURCE_REVISION_INVALID = 'source revision must be a 40-character lowercase Git commit ID'
const NODE_IMAGE = 'node:22-bookworm'
const CARGO_REGISTRY_PATH = '/usr/local/cargo/registry'
const CARGO_REGISTRY_VOLUME = 'ngg-cargo-registry'
const CARGO_CACHE_LOCK_LINKS = ['sh', '-euc', 'ln -sf "$CARGO_HOME/registry/.package-cache" "$CARGO_HOME/registry/.package-cache-mutate" "$CARGO_HOME"']
const CARGO_FETCH_SESSION_VARIABLE = 'NGG_CARGO_FETCH_SESSION'
const CARGO_FETCH_SESSION = `${process.pid}-${Date.now()}`
const CARGO_REGISTRY_FETCHES = new Map<string, Promise<void>>()
const CARGO_NET_OFFLINE = 'CARGO_NET_OFFLINE'
const CARGO_NET_OFFLINE_VALUE = 'true'
const CARGO_NET_ONLINE_VALUE = 'false'
const CARGO_DENY_HOME_PATH = '/opt/cargo-deny'
const CARGO_DENY_HOME_VOLUME = 'ngg-cargo-deny-home'
const CARGO_DENY_BINARY = `${CARGO_DENY_HOME_PATH}/bin/cargo-deny`
const ADVISORY_DATABASES = '/tmp/advisory-dbs'
const ADVISORY_FETCH_STAMP = 'NGG_ADVISORY_FETCHED_AT'
const ADVISORY_FETCH_ATTEMPTS = 4
const ADVISORY_FETCH_BACKOFF_SECONDS = 10
const ADVISORY_FETCH = `attempt=1; until ${CARGO_DENY_BINARY} --all-features fetch db; do if [ "$attempt" -ge ${ADVISORY_FETCH_ATTEMPTS} ]; then echo 'advisory database fetch failed ${ADVISORY_FETCH_ATTEMPTS} times: no advisory verdict, run the lane again when github.com is reachable' >&2; exit 1; fi; sleep $((attempt * ${ADVISORY_FETCH_BACKOFF_SECONDS})); attempt=$((attempt + 1)); done`
const CARGO_GIT_PATH = '/usr/local/cargo/git'
const CARGO_GIT_VOLUME = 'ngg-cargo-git'
const CARGO_TARGET_PATH = '/src/target'
const CARGO_CONTENT_FRESHNESS = '/src/tools/ci/cargo_cache_freshness.py'
const CARGO_CACHE_PREFIX = `ngg-cargo-target-${RUST_IMAGE.split('-')[0].replace(':', '-')}`
const CARGO_TARGET_VOLUME = `${CARGO_CACHE_PREFIX}-default`
const CARGO_SHARDED_TEST_VOLUME = `${CARGO_CACHE_PREFIX}-sharded-tests-snapshot-v1`
const CARGO_CLIPPY_VOLUME = `${CARGO_CACHE_PREFIX}-fast-clippy`
const CARGO_GUEST_PINS_VOLUME = `${CARGO_CACHE_PREFIX}-guest-pins`
const CARGO_GIT_CREDENTIAL_VOLUME = `${CARGO_CACHE_PREFIX}-git-credential`
const CARGO_CLI_BUILD_VOLUME_PREFIX = `${CARGO_CACHE_PREFIX}-cli-build`
const CARGO_MACOS_BUILD_VOLUME_PREFIX = `${CARGO_CACHE_PREFIX}-macos-build`
const RUSTC_TOKENS_PATH = '/var/cache/ngg-rustc-tokens'
const RUSTC_TOKENS_VOLUME = 'ngg-rustc-tokens'
// both CI shards share one engine and cache slot
const MUSL_SHARD_RUSTC_TOKENS_VOLUME = `${RUSTC_TOKENS_VOLUME}-musl`
const RUSTC_TOKENS_WRAPPER = '/src/tools/ci/rustc_tokens.py'
const HEAVY_RUSTC_WRAPPER = '/src/tools/ci/release_rustc.py'
const HEAVY_RUSTC_LOCK_PATH = '/tmp/ngg-heavy-rustc.lock'
const CARGO_RELEASE_DEFAULT_PROFILE = 'release-default'
const MACOS_RELEASE_VOLUME = `${CARGO_MACOS_BUILD_VOLUME_PREFIX}-gpui-${CARGO_RELEASE_DEFAULT_PROFILE}`
const GPUI_LINUX_RELEASE_VOLUME = `${CARGO_CACHE_PREFIX}-gpui-${CARGO_RELEASE_DEFAULT_PROFILE}`
const IOS_DEVICE_TARGET = 'aarch64-apple-ios'
const IOS_TARGETS = [IOS_DEVICE_TARGET, 'aarch64-apple-ios-sim']
const IOS_DEPLOYMENT_TARGET = '18.0'
const IOS_HEADER_ROOT = '/opt/darwin-headers'
const IOS_ZIG_HEADERS = '/zig/ziglang/lib/libc/include/any-darwin-any'
const IOS_DISCARDED_LINK = '/opt/discarded-link'
const IOS_BINDGEN_FEATURE ='bindgen'
const IOS_BINDGEN_BINARY = 'uniffi-bindgen-swift'
const COMPANION_IOS_OUTPUT = '/companion-ios-output'
const COMPANION_IOS_MODULE = 'companion_client'
const COMPANION_IOS_VOLUME = `${CARGO_CACHE_PREFIX}-companion-ios`
const EXCLUSIVE_CARGO_VOLUMES = [CARGO_SHARDED_TEST_VOLUME, MACOS_RELEASE_VOLUME, GPUI_LINUX_RELEASE_VOLUME]
const CARGO_SNAPSHOT = ['python3', '/src/tools/ci/cargo_test_targets.py']
const CLIPPY_DENY_WARNINGS = ['--', '-D', 'warnings']
const CLIPPY_ALL_TARGETS = [...CARGO_SNAPSHOT, 'clippy', '--locked', '--workspace', '--all-targets', '--keep-going', ...CLIPPY_DENY_WARNINGS]
const SIDE_BY_SIDE_LINTS = 2
const SIDE_BY_SIDE_CARGO_PROCESSES = 3
const EXECUTED_DIRECTORY = '/tmp/executed'
const SHARDED_CARGO_TESTS = '/src/tools/ci/sharded_cargo_tests.py'
const RUSTC_TOKENS_YIELD_VARIABLE = 'NGG_RUSTC_TOKENS_YIELD'
const PACKAGE_TEST_RUNNER = '/src/tools/ci/package_test.py'
const PACKAGE_TEST_BUILD = '--build'
const SHARDED_TEST_COPY_ROOT = shardPaths.copyRoot
const PACKAGE_TEST_COPY_ROOT = `${SHARDED_TEST_COPY_ROOT}-packages`
const PACKAGE_TEST_COPY_ROOT_VARIABLE = 'NGG_PACKAGE_TEST_COPY_ROOT'
const RUST_TEST_MANIFEST = '/tmp/rust-test-manifest.json'
const RUST_TEST_SHARDS = 4
const CI_TOOL_TEST_WORKERS = 4
const MAX_CONCURRENT_TEST_SHARDS = 4
const SHARD_TEST_THREAD_JOB_FACTOR = 2
const SHARED_GATE_TEST_SHARDS = 2
const RUST_TEST_USER = 'rust-test'
const RUST_TEST_HOME = `/home/${RUST_TEST_USER}`
const RUST_TEST_GIT_NAME = 'Rust test runner'
const RUST_TEST_GIT_EMAIL = 'rust-test@example.invalid'
const RUST_TEST_RUNNER = 'python3 /src/tools/ci/rust_test_runner.py'
const CARGO_TARGET_TMP_PATH = `${CARGO_TARGET_PATH}/tmp`
const GNU_RUST_TARGETS = ['X86_64_UNKNOWN_LINUX_GNU', 'AARCH64_UNKNOWN_LINUX_GNU']
const ROOT_OWNERSHIP_TEST = 'an_app_data_directory_owned_by_another_user_is_refused'
const STORE_PACKAGE = 'store'
const STORE_INTEGRATION_TEST = 'store_integration'
const STORE_PERMISSION_TEST_PREFIX = 'sql_permissions::'
const ROOT_ONLY_TESTS = [
  { package: STORE_PACKAGE, target: STORE_INTEGRATION_TEST, name: `${STORE_PERMISSION_TEST_PREFIX}${ROOT_OWNERSHIP_TEST}` },
]
const rootOnlyTests = (packageName: string, selects: (target: string) => boolean) =>
  ROOT_ONLY_TESTS.filter(test => test.package === packageName && selects(test.target))
const laneRootSkips = (packageName: string) => {
  const names = rootOnlyTests(packageName, () => true).map(test => test.name)
  return names.length === 0 ? [] : ['--', ...names]
}
const ROOT_ONLY_SKIP_ARGS = ROOT_ONLY_TESTS.flatMap(test => ['--skip', test.name])
const RUST_SOURCE = ['ci/tests/test_consolidated_integration_targets.py', 'companion/ios/Shared/Texts/**', 'companion/ios/GitVaneCompanion.xcodeproj/project.pbxproj', 'Cargo.toml', 'Cargo.lock', 'LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', 'deny.toml', 'ci/dagger-lease/dagger-lease', 'ci/tests/fixtures/gpl3/**', 'rustfmt.toml', 'rust-toolchain.toml', 'crates/**', 'nix/guest-account-launch.py', 'nix/guest-conflict-bundle-reader.py', 'nix/guest-layer-build.py', 'nix/guest-commands.json', 'nix/guest-egress.py', 'nix/egress-timeouts.json', 'nix/guest-inbox.h', 'nix/guest-input.h', 'nix/guest-mcp-channel.h', 'nix/guest-profile-control.h', 'nix/guest-sha256.h', 'nix/guest-shell.h', 'nix/guest-services.h', 'nix/guest-services.py', 'nix/guest-mcp-relay.c', 'nix/guest-preview-proxy.c', 'nix/guest-task-service.c', 'nix/agent-guest-image.nix', 'nix/guest-claude-layer.py', 'nix/guest-crate-licences.py', 'nix/guest-docker.py', 'docs/guest-image-licenses.md', 'nix/gitvane-gpui.nix', 'flake.nix', 'flake.lock', 'nix/verify-guest-kernel.py', 'packaging/linux/apparmor/**', 'packaging/linux/gitvane.desktop', 'packaging/macos/**', 'packaging/icons/**', 'tools/benchmarks/microvm/**', 'tools/e2e/**', 'vendor/git2/**', 'vendor/libgit2-sys/**', 'vendor/gpui-*/**', 'vendor/accesskit_macos/**', 'vendor/PINS.toml', 'tools/ci/**', 'tools/ci/gate_summary.py', 'tools/ci/tests/fixtures/gate/**', 'tools/macos-dev-codesign-runner.sh', 'tools/macos-entitlements.plist', 'ci/src/index.ts', 'ci/src/verify-lanes.ts', 'ci/src/sharded_cargo_paths.json', 'ci/src/guest_image.ts', 'ci/src/resource-sizing.ts', 'ci/src/verify-lane-names.ts', '.github/rulesets/owner-updates-main.json', '.github/rulesets/verified-protected-branches.json', '.github/workflows/*.yml', '.envrc', 'Makefile', 'nix/webview-wpe.nix', 'nix/wpewebkit.nix']
const NOTICE_FILES: [string, string][] = [['LICENSE', 'LICENSE'], ['NOTICE', 'NOTICE'], ['THIRD_PARTY_NOTICES.txt', 'THIRD_PARTY_NOTICES.txt'], ['vendor/libgit2-sys/libgit2/COPYING', 'LIBGIT2_COPYING'], ['vendor/gpui-kit-assets/LICENSE-LUCIDE', 'LICENSE-LUCIDE']]
const withNotices = (output: Directory, source: Directory): Directory => NOTICE_FILES.reduce((directory, [from, to]) => directory.withFile(to, source.file(from)), output)
const DOC_TESTS = 'docs/tests'
const CI_TOOL_TESTS = 'tools/ci/tests'
const CI_TESTS = 'ci/tests'
const PARALLEL_UNITTEST = 'tools/ci/parallel_unittest.py'
const CHANGED_PATHS_FILE = '/tmp/changed-paths'
const emptyChangedPaths = (): File => dag.directory().withNewFile('changed-paths', '').file('changed-paths')
const discoveryProbe = (root: string, subject: string) =>
  `import unittest; suite = unittest.defaultTestLoader.discover('${root}'); ` +
  `assert suite.countTestCases() > 0, 'no ${subject} tests discovered'`
const CI_TEST_SOURCE = ['rust-toolchain.toml', '.github/rulesets/owner-updates-main.json', '.github/rulesets/verified-protected-branches.json', '.github/workflows/verify.yml', '.github/workflows/guest-image.yml', '.github/workflows/desktop-bundles.yml', '.github/workflows/pr-checks.yml', 'ci/src/**', 'ci/dagger-lease/**', 'ci/src/index.ts', 'ci/src/guest_arch.ts', 'ci/src/guest_image.ts', 'ci/src/sidecar_bundle.ts', 'flake.nix', 'flake.lock', 'nix/**', 'ci/src/resource-sizing.ts', 'ci/src/verify-lanes.ts', 'ci/src/verify-lane-names.ts', 'ci/tests/**', 'tools/e2e/**', 'tools/benchmarks/microvm/**', 'tools/benchmarks/README.md', 'crates/**/tests/**', 'crates/gitvane-core/tests', 'crates/agents/tests/**', 'tools/ci/**', 'tools/ci/gate.py', 'tools/ci/lane_population.py', 'crates/*/Cargo.toml', 'crates/providers/remote/Cargo.toml', 'crates/agents/src/lib.rs', 'crates/agent-mcp/Cargo.toml', 'crates/agent-mcp/src/**', 'crates/agent-mcp/tests/*.rs', 'crates/agent-mcp/tests/agent-mcp/main.rs', 'crates/cli/Cargo.toml', 'crates/cli/src/commands/mod.rs', 'crates/cli/tests/*.rs', 'crates/cli/tests/cli/main.rs', 'crates/cli/tests/stash.rs', 'crates/daemon-binding/tests/worker_binding.rs', 'crates/daemon/tests/**', 'crates/providers/remote/tests/daemon_artifact.rs', 'crates/engine/*/Cargo.toml', 'crates/**/src/**', 'crates/gitvane-gpui/locales/**', 'crates/texts/locales/**', 'crates/engine/git/tests/*.rs', 'crates/engine/git/tests/engine-git/main.rs', 'crates/engine/git/tests/ssh_transport.rs', 'crates/engine/git/tests/stashes.rs', 'crates/store/Cargo.toml', 'crates/store/src/schema.rs', 'crates/store/tests/*.rs', 'crates/store/tests/store/main.rs', 'crates/store/tests/sql_permissions.rs', 'crates/providers/Cargo.toml', 'crates/providers/tests/*.rs', 'crates/providers/tests/providers/main.rs', 'crates/shared-types/Cargo.toml', 'crates/shared-types/tests/*.rs', 'crates/shared-types/tests/shared-types/main.rs', 'crates/gitvane-gpui/Cargo.toml', 'crates/gitvane-gpui/tests/*.rs', 'crates/gitvane-gpui/tests/gitvane-gpui/main.rs', 'crates/workspace-runtime/Cargo.toml', 'crates/workspace-runtime/tests/*.rs', 'crates/workspace-runtime/tests/workspace-runtime/main.rs', 'packaging/linux/apparmor/**', 'Cargo.toml', 'vendor/gpui-*/**', 'vendor/accesskit_macos/**', 'vendor/git2/**', 'vendor/libgit2-sys/**', 'vendor/PINS.toml', 'Cargo.lock', 'THIRD_PARTY_NOTICES.txt', 'crates/shared-types/src/remote_protocol.rs', 'AGENTS.md', 'README.md', 'docs/guest-image-licenses.md', 'docs/install-testers.md', 'docs/tests/**', '.envrc', 'Makefile']
const SOURCE_FILTER_PROBE = '/source-filter-probe'
const SOURCE_FILTER_PATHS = ['src/control.ts', 'CLAUDE.md', 'AGENTS.override.md', '.envrc.local', '.claude/settings.json', '.claude/worktrees/agent-probe/.git', '.codex/hooks.json', 'tools/shims/git', 'tools/youtrack/yt']
const SOURCE_IGNORE = ['.DS_Store', '**/.DS_Store', '.claude', '.codex', 'CLAUDE.md', 'AGENTS.override.md', 'tools/shims', 'tools/youtrack', '.git', '.direnv', '**/target', '**/node_modules', '**/__pycache__', '**/dist', '**/.next', '**/.vinext', '**/.wrangler', '**/*.tsbuildinfo', '.env*', '!.envrc', '.gate.*', 'crates/providers/graphql/octokit/**', '!crates/providers/graphql/octokit/schema.graphql']
const CARGO_LOCKFILE = 'Cargo.lock'
const MUSL_IMAGE = 'rust:1.98-alpine3.23@sha256:4743b6231029d726d7a0f81d730a7c9f4eff23225a4499c01e275efb5e260235'
const MUSL_RUNTIME_IMAGE = 'alpine:3.23@sha256:fd791d74b68913cbb027c6546007b3f0d3bc45125f797758156952bc2d6daf40'
const MUSL_PACKAGES = ['build-base', 'musl-dev', 'pkgconf', 'openssl-dev', 'openssl-libs-static', 'zlib-dev', 'zlib-static', 'python3', 'git', 'lld', 'file', 'mimalloc2']
// musl malloc spends most rustc time in the kernel
const MUSL_COMPILER_ALLOCATOR = '/usr/lib/libmimalloc.so.2'
const MUSL_NATIVE_RUSTFLAGS = '-C target-feature=+crt-static -C link-arg=-fuse-ld=lld'
const MUSL_TARGET_AARCH64 = 'aarch64-unknown-linux-musl'
const MUSL_TARGET_X86_64 = 'x86_64-unknown-linux-musl'
const ENGINE_PLATFORM_ARM64 = 'linux/arm64' as Platform
const ENGINE_PLATFORM_AMD64 = 'linux/amd64' as Platform
const MUSL_PLATFORMS: Record<string, Platform | undefined> = { [MUSL_TARGET_AARCH64]: ENGINE_PLATFORM_ARM64, [MUSL_TARGET_X86_64]: ENGINE_PLATFORM_AMD64 }
const MUSL_NATIVE_TARGETS: Record<string, string | undefined> = { [ENGINE_PLATFORM_ARM64]: MUSL_TARGET_AARCH64, [ENGINE_PLATFORM_AMD64]: MUSL_TARGET_X86_64 }
const MUSL_TEST_TARGETS: Record<string, string | undefined> = { aarch64: MUSL_TARGET_AARCH64, x86_64: MUSL_TARGET_X86_64 }
const MUSL_ZIG_TARGETS: Record<string, string | undefined> = { [MUSL_TARGET_AARCH64]: 'aarch64-linux-musl', [MUSL_TARGET_X86_64]: 'x86_64-linux-musl' }
const MUSL_TARGET_CFLAGS: Record<string, string | undefined> = { [MUSL_TARGET_AARCH64]: '-mno-outline-atomics' }
const MUSL_TARGET_UNSUPPORTED = 'musl lanes require aarch64-unknown-linux-musl or x86_64-unknown-linux-musl'
const TEST_BINARY_ARCHITECTURES = ['x86_64', 'aarch64']
const TEST_BINARY_PLATFORMS: Record<string, Platform | undefined> = { x86_64: ENGINE_PLATFORM_AMD64, aarch64: ENGINE_PLATFORM_ARM64 }
const TEST_BINARY_ARCH_UNSUPPORTED = 'test binaries support x86_64, aarch64, or native architecture'
const MUSL_LINT_TARGET = 'x86_64-unknown-linux-musl'
const MACOS_PACKAGE_DAEMON_TARGETS = [DAEMON_MACOS_TARGET, MUSL_TARGET_X86_64, MUSL_TARGET_AARCH64]
const DAEMON_RESOURCE_DIRECTORY = 'daemon-bundles'
const CARGO_FETCH_TARGETS = [MUSL_TARGET_AARCH64, MUSL_TARGET_X86_64, ...Object.keys(MACOS_ARCHITECTURES)]
const MUSL_GATED_TEST_SOURCE = 'crates/daemon/tests/ssh_owned_process.rs'
const MUSL_DAEMON_TESTS = ['probe', 'process', 'dependency_boundary', 'prepare_bootstrap', 'owned_process', 'ssh_owned_process']
const MUSL_POPULATION_SOURCES = ['crates/daemon/tests/prepare_bootstrap.rs', MUSL_GATED_TEST_SOURCE]
const POPULATION_SOURCE_SEPARATOR = ','
const DAEMON_ARTIFACT_TEST = 'daemon_artifact'
const DAEMON_ARTIFACT_SHARED_TYPES = 'shared-types'
const DAEMON_ARTIFACT_REMOTE = 'providers-remote'
const DAEMON_PACKAGE = 'gitvane-daemon'
const DAEMON_ARTIFACT_SHARED_TYPES_TARGET = 'shared_types_integration'
// One package set, so cargo unifies features once for all musl tests.
const MUSL_TEST_PACKAGES = [DAEMON_PACKAGE, DAEMON_ARTIFACT_SHARED_TYPES, DAEMON_ARTIFACT_REMOTE].flatMap(name => ['-p', name])
const PRODUCTION_CHECKS = [['-p', CLI_PACKAGE], ['-p', DAEMON_PACKAGE]]
const yieldingRustc = (container: Container): Container => container.withEnvVariable(RUSTC_TOKENS_YIELD_VARIABLE, '1')
const clippyProduction = (container: Container): Container => container.withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', ...PRODUCTION_CHECKS.flat(), '--lib', '--bins', '--keep-going', ...CLIPPY_DENY_WARNINGS])
const clippyPackages = (container: Container, packages: string[]): Container => {
  const linted = container.withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', ...packages.flatMap(name => ['-p', name]), '--all-targets', '--keep-going', ...CLIPPY_DENY_WARNINGS])
  const production = PRODUCTION_CHECKS.filter(([, name]) => packages.includes(name)).flat()
  return production.length === 0 ? linted : linted.withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', ...production, '--lib', '--bins', '--keep-going', ...CLIPPY_DENY_WARNINGS])
}
const DAEMON_CACHE_PREFIX = 'ngg-daemon'
const DAEMON_RELEASE_PROFILE = 'daemon-release'
const DAEMON_DEV_PROFILE = 'dev'
const DAEMON_DEV_OUTPUT = 'debug'
const DEV_GUEST_PINS_PATH = '/opt/gitvane-dev-guest-pins.txt'
const DAEMON_EXPECTED_GUEST_PINS_PATH = '/expected-guest-pins.txt'
const DAEMON_RELEASE_GUEST_PINS_SOURCE = 'crates/workspace-runtime/src/guest_image_pins.txt'
const DEV_GUEST_IMAGE_PINS_VARIABLE = 'GITVANE_DEV_GUEST_IMAGE_PINS'
const DEV_STRIPPED_OVERRIDES: [string, string][] = [['CARGO_PROFILE_DEV_DEBUG', '0'], ['CARGO_PROFILE_DEV_STRIP', 'symbols']]
const DEV_PROFILE_OVERRIDES: [string, string][] = [['CARGO_PROFILE_DEV_OPT_LEVEL', '2'], ...DEV_STRIPPED_OVERRIDES]
const CLI_PROFILE_OVERRIDES: [string, string][] = [['CARGO_PROFILE_DEV_DEBUG_ASSERTIONS', 'false'], ...DEV_PROFILE_OVERRIDES]
const GUEST_PINS_CONCURRENT_BUILDS = 2
const GUEST_PINS_RELEASE_LTO_VARIABLE = 'CARGO_PROFILE_RELEASE_LTO'
const GUEST_PINS_RELEASE_LTO = 'off'
const GUEST_PINS_RELEASE_OPT_LEVEL_VARIABLE = 'CARGO_PROFILE_RELEASE_OPT_LEVEL'
const GUEST_PINS_RELEASE_OPT_LEVEL = '0'
const GUEST_PINS_RELEASE_CODEGEN_UNITS_VARIABLE = 'CARGO_PROFILE_RELEASE_CODEGEN_UNITS'
const GUEST_PINS_RELEASE_CODEGEN_UNITS = '256'
const DAEMON_RELEASE_CACHE = `rust-1.98-${DAEMON_RELEASE_PROFILE}`
const DAEMON_MUSL_CROSS_FEATURE = 'musl-cross'
const DAEMON_STAGED_BUNDLE = '/staged-bundle'
const DAEMON_VERIFY_TOOL = '/opt/daemon/verify_daemon_bundle'
const DAEMON_NATIVE_PROBE_TOOL = '/opt/daemon/native-probe'
const DAEMON_ZIG_CC_FILE = 'zigcc-musl'
const DAEMON_ZIG_CC = `/opt/zig/${DAEMON_ZIG_CC_FILE}`
const DAEMON_ZIG_CC_MODE = '755'
const DAEMON_CROSS_PACKAGES = ['py3-pip', 'perl']
const DAEMON_OPENSSL_VENDOR_ENABLED = '0'
const DAEMON_TEST_CACHE = 'rust-1.98-test'
const DAEMON_CHECK_CACHE = 'rust-1.98-check'
const CARGO_REAL_ACCEPTANCE = 'tools/ci/acceptance/run_parallel.py'
const CARGO_REAL_ACCEPTANCE_JOBS = '1'
const SOAK_SCRIPT = 'tools/ci/soak.py'
const MAX_SOAK_RUNS = 2_147_483_647
const PACKAGE_NAME_PATTERN = /^[A-Za-z0-9][A-Za-z0-9_-]*$/
const LANE_TEST_TARGET_PATTERN = /^[A-Za-z0-9_]+$/
const NIX_LANE_PACKAGE = 'webview-wpe'
const NIX_LANE_TEST_TARGETS = ['rules', 'helper']
const NIX_LANE_LIB_TARGET = 'lib'
const LORE_LANE_PACKAGE = 'engine-lore-helper'
const LORE_LANE_TEST_TARGETS = ['repository', NIX_LANE_LIB_TARGET]
const LORE_HELPER_PATH = '/src/crates/engine/lore-helper'
const LORE_HELPER_BINARY = 'gitvane-lore'
const LORE_HELPER_LICENCES = 'THIRD_PARTY_LICENSES'
const LORE_HELPER_NOTICES = 'LORE_HELPER_LICENSES'
const LORE_HELPER_NOTICES_TOOL = 'tools/ci/lore_helper_notices.py'
const LORE_HELPER_STEP = 'lore-helper-release'
// more rustc threads do not fit lore-revision into an 11.4 GB engine: 9.3 GB at 2
const LORE_HELPER_RELEASE_JOBS = 2
const LORE_SERVER_IMAGE = 'ghcr.io/epicgames/lore/loreserver:0.16.0@sha256:7a2fb1ba6e68f4e1a3dff8583aabf9e345d8d535b75e3517f9043af620b9fbe2'
const LORE_SERVER_FILES = ['usr/local/bin/loreserver', 'usr/lib/x86_64-linux-gnu/**']
const LORE_SERVER_KIT = '/lore-server-kit'
const LORE_SERVER_KIT_TOOL = '/src/tools/ci/lore_server_kit.py'
const LORE_SERVER_SMALL_DISK_BYTES = 24 * 1024 * 1024
const LORE_SERVER_PROOF_SECONDS = 900
const LORE_HELPER_VOLUME = `${CARGO_CACHE_PREFIX}-lore-helper`
const LORE_HELPER_MACOS_TARGET = 'aarch64-apple-darwin'
const LORE_HELPER_LINUX_PLATFORMS: Record<string, string | undefined> = { 'x86_64-unknown-linux-gnu': 'linux/amd64', 'aarch64-unknown-linux-gnu': 'linux/arm64' }
const LORE_HELPER_TARGET_UNSUPPORTED = 'the Lore helper is built for aarch64-apple-darwin, x86_64-unknown-linux-gnu and aarch64-unknown-linux-gnu'
const LORE_HELPER_STEPS = `cd ${LORE_HELPER_PATH}
find . ../lore ../lore-wire ../../shared-errors -name '*.rs' -exec touch {} +
began=$(date +%s)
passed() { echo "lore_helper step=$1 seconds=$(($(date +%s) - began)) memory_peak_bytes=$(cat /sys/fs/cgroup/memory.peak 2>/dev/null)"; }`
const NIX_LANE_SKIP_REASON = 'no Nix cache is set; build by hand with make nix-package NIX_PACKAGE=webview-wpe'
const FAST_GATE_BUDGET_MINUTES = 15
const FAST_GATE_BUDGET_MS = FAST_GATE_BUDGET_MINUTES * 60_000

class FastGateBudgetExceeded extends Error {
  constructor() {
    super(`fast gate exceeded the ${FAST_GATE_BUDGET_MINUTES} minute wall clock budget`)
  }
}

interface LaneGate {
  packageName: string
  testTargets: string[]
}
const REMOTE_LIVE_PACKAGE = 'providers-remote'
const REMOTE_BOOTSTRAP_TEST = 'ssh_bootstrap'
const MICROVM_MEASUREMENT_PACKAGE = 'agents'
const MICROVM_MEASUREMENT_TEST = 'agents_integration'
const REMOTE_LIVE_COMPILER_ARTIFACT = 'compiler-artifact'
const E2E_FIXTURE_PACKAGE = 'engine-git'
const E2E_FIXTURE_BINARY = 'e2e_fixtures'
const LANE_POPULATION = ['python3', '/src/tools/ci/lane_population.py']
const LANE_TARGETS = ['python3', '/src/tools/ci/lane_targets.py']
const VENDOR_PINS_SCRIPT = 'tools/ci/vendor_pins.py'
const VENDOR_PINS_ARCHIVES = `${CARGO_REGISTRY_PATH}/vendor-pin-archives`
const VENDOR_PINS_STAGED = '/vendor-staged'
const VENDOR_PINS_SOURCE = ['PINS.toml', 'accesskit_macos/**', 'gpui-*/**', 'git2/**', 'libgit2-sys/**']
const LANE_POPULATION_HEADERS = 'headers'
const LANE_POPULATION_EXPECTED_TEST_COUNT = 'expected-test-count'
const REVIEW_SCALE_TEST_COUNT = '1'
const LANE_POPULATION_GATED = 'gated'
const LANE_POPULATION_PLATFORM = 'platform'
const LANE_RUN_ID_VARIABLE = 'NGG_LANE_RUN_ID'
const CAPACITY_PROBE_RUN_ID_VARIABLE = 'NGG_CAPACITY_PROBE_RUN_ID'
const CAPACITY_PROBE_PATH = '/probe/resource_observation.py'
const RESOURCE_OBSERVATION_PATH = 'tools/ci/resource_observation.py'
const MILLISECONDS_PER_SECOND = 1000
const LANE_TIMING_DECIMAL_PLACES = 3
const GPUI_BINARY_STEP = 'gpui-binary'
const PACKAGE_STEP = 'package'
const DAEMON_PROBE_STEP = 'daemon-probe'
const LIST_WORKSPACE_SOURCES = 'find crates vendor -type f | LC_ALL=C sort'
const WORKSPACE_SOURCES_LIST = '/tmp/workspace-sources'
const MACOS_APP_DAEMON_DIRECTORY = 'daemon'
const MACOS_DAEMON_PROBE_DIRECTORY = 'probe'
const MACOS_DAEMON_PROBE_PLATFORM = `${MACOS_DAEMON_PROBE_DIRECTORY}/platform`
const MACOS_PART_PLATFORM_UNKNOWN = 'gpui-macos-bundle: the daemon part names no known engine platform'
const MACOS_DAEMON_VERIFIER = `${MACOS_DAEMON_PROBE_DIRECTORY}/verify_daemon_bundle`
const MACOS_DAEMON_NATIVE_PROBE = `${MACOS_DAEMON_PROBE_DIRECTORY}/native-probe`
const MACOS_PARTS_INCOMPLETE = 'gpui-macos-bundle needs both --app and --daemons, or neither'
const MACOS_SDK_REQUIRED = 'gpui-macos-bundle needs --macos-sdk unless --app and --daemons are given'
const LINUX_PARTS_INCOMPLETE = 'gpui-linux-deb needs --app, --cli and --daemons, or none of them'
const LINUX_DAEMON_INSTALL_DIRECTORY = `lib/GitVane/${DAEMON_RESOURCE_DIRECTORY}/${MUSL_TARGET_X86_64}`
const LINUX_PART_REVISION_MISMATCH = 'gpui-linux-deb: a part was built from another source revision'
const MACOS_PART_REVISION_MISMATCH = 'gpui-macos-bundle: a part was built from another source revision'

function withBuildCommit(commit: string): (container: Container) => Container {
  if (commit !== '' && !SOURCE_REVISION_PATTERN.test(commit)) throw new Error(SOURCE_REVISION_INVALID)
  return container => commit === '' ? container : container.withEnvVariable(BUILD_COMMIT_VARIABLE, commit.slice(0, BUILD_COMMIT_LENGTH))
}

function withReleaseTag(tag: string): (container: Container) => Container {
  requireReleaseTag(tag)
  return container => tag === '' ? container : container.withEnvVariable(RELEASE_TAG_VARIABLE, tag)
}

const withHeavyRustcLimit = (threads: Record<string, number>) => (container: Container): Container => container
  .withEnvVariable('RUSTC_WRAPPER', HEAVY_RUSTC_WRAPPER)
  .withEnvVariable('NGG_HEAVY_RUSTC_THREADS', JSON.stringify(threads))
  .withEnvVariable('NGG_HEAVY_RUSTC_LOCK', HEAVY_RUSTC_LOCK_PATH)

function withInstalledGpuiBinaries(cargo: string, binaries: string[], linkJobs: number, directory: string, format: string, output: string): (container: Container) => Container {
  const install = binaries.flatMap((name) => [`file ${directory}/${name} | grep -E '${format}'`, `install -D -m 0755 ${directory}/${name} ${output}/${name}`])
  return (container) => container.withExec(['sh', '-ec', [
    `${LIST_WORKSPACE_SOURCES} > ${WORKSPACE_SOURCES_LIST}`,
    `${CARGO_SNAPSHOT.join(' ')} ${cargo} --lib`,
    // a file the lib pass writes there makes the bin pass rebuild
    `${LIST_WORKSPACE_SOURCES} | LC_ALL=C comm -13 ${WORKSPACE_SOURCES_LIST} - | while IFS= read -r written; do echo "build wrote into the sources: $written"; rm -- "$written"; done`,
    `${CARGO_SNAPSHOT.join(' ')} ${cargo} ${binaries.map((name) => `--bin ${name}`).join(' ')} --jobs ${linkJobs}`,
    ...install,
  ].join('\n')])
}

// only the last pass may use the link jobs, libraries need 2 GiB per job
function releaseDaemonPasses(target: string, linkJobs: number, withDaemon: boolean): string {
  const build = [...CARGO_SNAPSHOT, 'build', '--locked', '--profile', DAEMON_RELEASE_PROFILE, '-p', DAEMON_PACKAGE, '--target', target].join(' ')
  return [
    `${build} --lib`,
    `${build} --bin verify_daemon_bundle`,
    ...(withDaemon ? [`${build} --bin ${DAEMON_BINARY} --jobs ${linkJobs}`] : []),
  ].join('\n')
}

function cliSchemaFromSource(output: string): string {
  return `sed -En '${CLI_SCHEMA_SOURCE_SED}' ${CLI_SCHEMA_SOURCE} > ${output}/${CLI_SCHEMA_FILE} && test -s ${output}/${CLI_SCHEMA_FILE}`
}

function withAccountRelayUrl(url: string): (container: Container) => Container {
  return container => url === '' ? container : container.withEnvVariable(ACCOUNT_RELAY_URL_BUILD_VARIABLE, url)
}

function withProfileOverrides(overrides: [string, string][]): (container: Container) => Container {
  return container => overrides.reduce((current, [name, value]) => current.withEnvVariable(name, value), container)
}

function withDevGuestPins(devGuestPins?: File): (container: Container) => Container {
  return container => devGuestPins === undefined ? container : container
    .withMountedFile(DEV_GUEST_PINS_PATH, devGuestPins)
    .withEnvVariable(DEV_GUEST_IMAGE_PINS_VARIABLE, DEV_GUEST_PINS_PATH)
    .with(withProfileOverrides(DEV_PROFILE_OVERRIDES))
}

async function timedStep<T>(step: string, work: () => Promise<T>): Promise<T> {
  const started = Date.now()
  console.error(`ci_step_start step=${step} at=${new Date(started).toISOString()}`)
  try {
    return await work()
  } finally {
    const ended = Date.now()
    console.error(`ci_step_end step=${step} at=${new Date(ended).toISOString()} elapsed_s=${((ended - started) / MILLISECONDS_PER_SECOND).toFixed(LANE_TIMING_DECIMAL_PLACES)}`)
  }
}

function laneTiming(name: string, started: number): string {
  return `ci_lane_time lane=${name} elapsed_s=${((Date.now() - started) / MILLISECONDS_PER_SECOND).toFixed(LANE_TIMING_DECIMAL_PLACES)}`
}

function remoteLiveTestExecutablePath(buildLog: string, testName: string): string {
  for (const line of buildLog.split('\n')) {
    const trimmed = line.trim()
    if (trimmed.length === 0) continue
    const message = JSON.parse(trimmed)
    const kind: unknown = message?.target?.kind
    if (
      message.reason === REMOTE_LIVE_COMPILER_ARTIFACT &&
      Array.isArray(kind) &&
      kind.includes('test') &&
      message.target?.name === testName &&
      typeof message.executable === 'string'
    ) {
      return message.executable
    }
  }
  throw new Error(`${testName}: no compiler-artifact test executable in cargo output`)
}

@object()
export class Ci {
  @func()
  cacheSlot: string

  @func()
  engineSlots: number

  @func()
  engineMemoryBytes: number

  @func()
  engineLeased: boolean

  constructor(cacheSlot: string = '', engineSlots: number = AUTO_SIZING, engineMemoryBytes: number = AUTO_SIZING, engineLeased: boolean = false) {
    if (!Number.isSafeInteger(engineSlots) || engineSlots <= 0) throw new Error('Engine slots must be supplied explicitly')
    if (!Number.isSafeInteger(engineMemoryBytes) || engineMemoryBytes < AUTO_SIZING) throw new Error('Engine memory bytes must be a non-negative integer')
    if (engineLeased && engineMemoryBytes === AUTO_SIZING) throw new Error('DAGGER_ENGINE_MEMORY_BYTES is required on a leased engine: the broker has to send memory_bytes')
    this.cacheSlot = cacheSlot
    this.engineSlots = engineSlots
    this.engineMemoryBytes = engineMemoryBytes
    this.engineLeased = engineLeased
  }

  private cargoTargetVolume(name: string): string {
    return this.cacheSlot && !EXCLUSIVE_CARGO_VOLUMES.includes(name) ? `${name}-slot-${this.cacheSlot}` : name
  }

  @func()
  async guestImage(@argument({ ignore: SOURCE_IGNORE }) source: Directory, arch: string = '', buildId: string = ''): Promise<Directory> {
    return guestImage(source, arch, buildId)
  }

  @func()
  guestImageSources(@argument({ ignore: SOURCE_IGNORE }) source: Directory, buildId: string = ''): Directory {
    return guestImageSources(source, buildId)
  }

  @func()
  async sidecarBundle(@argument({ ignore: SOURCE_IGNORE }) source: Directory, arch: string = ''): Promise<Directory> {
    return sidecarBundle(source, arch)
  }

  /**
   * Builds one flake package for Linux in the pinned nix container and returns its output listing.
   */
  @func()
  async nixPackage(@argument({ ignore: SOURCE_IGNORE }) source: Directory, packageName: string, arch: string = '', nixCache: string = ''): Promise<string> {
    return nixPackage(source, packageName, arch, nixCache)
  }

  /**
   * Fetches the page view engine from the Nix cache without building anything.
   */
  @func()
  async nixCacheFetch(@argument({ ignore: SOURCE_IGNORE }) source: Directory, nixCache: string): Promise<string> {
    return nixCacheFetch(source, nixCache)
  }

  /**
   * Runs the Python tests under nix/tests against flake evaluation in the pinned nix container.
   */
  @func()
  async nixTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, arch: string = ''): Promise<string> {
    return nixTests(source, arch)
  }

  private e2eDockerContainer(source: Directory): Container {
    return source.directory(E2E_SOURCE).dockerBuild()
  }

  @func()
  async e2eAutoFastFixtures(@argument({ ignore: SOURCE_IGNORE }) source: Directory, fixtureBin: File): Promise<string> {
    return this.e2eDockerContainer(source)
      .withFile(`/usr/local/bin/${E2E_FIXTURE_BINARY}`, fixtureBin)
      .withFile('/auto_fast.py', source.file(`${E2E_SOURCE}/auto_fast.py`))
      .withFile('/ssh_smoke.py', source.file(`${E2E_SOURCE}/ssh_smoke.py`))
      .withExec(['python3', '/auto_fast.py'])
      .stdout()
  }

  @func()
  async e2eDockerDriver(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.e2eDockerContainer(source)
      .withFile('/ssh_smoke.py', source.file(`${E2E_SOURCE}/ssh_smoke.py`))
      .withExec(['python3', '/ssh_smoke.py'])
      .stdout()
  }

  @func()
  async e2eIncusDriver(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    endpoint: string,
    publicKey: File,
    ca: Secret,
    certificate: Secret,
    key: Secret,
    project: string = E2E_INCUS_PROJECT,
  ): Promise<string> {
    if (!/^https:\/\/[^/]+$/.test(endpoint)) throw new Error('Incus endpoint must be an HTTPS origin')
    return dag.container().from(PYTHON_IMAGE)
      .withFile('/driver.py', source.file(`${E2E_SOURCE}/drivers.py`))
      .withMountedFile(E2E_PUBLIC_KEY_PATH, publicKey)
      .withMountedSecret(E2E_CA_PATH, ca)
      .withMountedSecret(E2E_CERT_PATH, certificate)
      .withMountedSecret(E2E_KEY_PATH, key)
      .withExec([
        'python3', '/driver.py', 'incus', '--public-key', E2E_PUBLIC_KEY_PATH,
        '--incus-endpoint', endpoint, '--incus-ca', E2E_CA_PATH,
        '--incus-cert', E2E_CERT_PATH, '--incus-key', E2E_KEY_PATH,
        '--incus-project', project,
      ])
      .stdout()
  }

  @func()
  async e2eAutoScaleFixture(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    endpoint: string,
    publicKey: File,
    ca: Secret,
    certificate: Secret,
    key: Secret,
    sourcePath: string,
    fixtureBinary: string,
    project: string = E2E_INCUS_PROJECT,
  ): Promise<string> {
    if (!/^https:\/\/[^/]+$/.test(endpoint)) throw new Error('Incus endpoint must be an HTTPS origin')
    return dag.container().from(PYTHON_IMAGE)
      .withFile('/driver.py', source.file(`${E2E_SOURCE}/drivers.py`))
      .withFile('/auto_scale_incus.py', source.file(`${E2E_SOURCE}/auto_scale_incus.py`))
      .withMountedFile(E2E_PUBLIC_KEY_PATH, publicKey)
      .withMountedSecret(E2E_CA_PATH, ca)
      .withMountedSecret(E2E_CERT_PATH, certificate)
      .withMountedSecret(E2E_KEY_PATH, key)
      .withExec([
        'python3', '/auto_scale_incus.py', '--public-key', E2E_PUBLIC_KEY_PATH,
        '--source', sourcePath, '--fixture-binary', fixtureBinary,
        '--incus-endpoint', endpoint, '--incus-ca', E2E_CA_PATH,
        '--incus-cert', E2E_CERT_PATH, '--incus-key', E2E_KEY_PATH,
        '--incus-project', project,
      ])
      .stdout()
  }

  private async engineCapacity(source: Directory, runId: string = ''): Promise<EngineCapacity> {
    const probeRunId = `${runId}-${Date.now()}-${Math.random()}`
    const output = await dag.container().from(PYTHON_IMAGE)
      .withFile(CAPACITY_PROBE_PATH, source.file(RESOURCE_OBSERVATION_PATH))
      .withEnvVariable(CAPACITY_PROBE_RUN_ID_VARIABLE, probeRunId)
      .withExec(['python3', CAPACITY_PROBE_PATH, '--capacity'])
      .stdout()
    const probed = { ...JSON.parse(output) as EngineCapacity, lease_slots: this.engineSlots }
    return this.engineMemoryBytes === AUTO_SIZING ? probed : { ...probed, lease_memory_bytes: this.engineMemoryBytes }
  }

  private async probedCargoJobs(source: Directory, override: number = AUTO_SIZING): Promise<number> {
    return sizeGate(await this.engineCapacity(source), override).cargoJobs
  }

  private async probedReleaseSizing(source: Directory, requestedJobs: number = 0): Promise<ReleaseSizing> {
    return sizeReleaseBuild(await this.engineCapacity(source), requestedJobs)
  }

  private async probedHeavyRustcThreads(source: Directory, requestedJobs: number = 0): Promise<Record<string, number>> {
    return sizeHeavyRustcThreads(await this.engineCapacity(source), requestedJobs)
  }

  private async fetchCargoRegistry(source: Directory): Promise<void> {
    const rustSource = dag.directory().withDirectory('/', source, { include: RUST_SOURCE })
    const digest = await rustSource.digest()
    const pending = CARGO_REGISTRY_FETCHES.get(digest)
    if (pending !== undefined) {
      return pending
    }
    let fetch = dag.container().from(RUST_IMAGE)
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(CARGO_CACHE_LOCK_LINKS)
      .withDirectory('/src', rustSource)
      .withWorkdir('/src')
      .withEnvVariable(CARGO_FETCH_SESSION_VARIABLE, CARGO_FETCH_SESSION)
      .withExec(['cargo', 'fetch', '--locked'])
    for (const target of CARGO_FETCH_TARGETS) {
      fetch = fetch.withExec(['cargo', 'fetch', '--locked', '--target', target])
    }
    const fetched = fetch.sync().then(() => undefined)
    CARGO_REGISTRY_FETCHES.set(digest, fetched)
    return fetched
  }

  private muslPlatform(target: string): Platform {
    const platform = MUSL_PLATFORMS[target]
    if (platform === undefined) throw new Error(MUSL_TARGET_UNSUPPORTED)
    return platform
  }

  private withMuslCFlags(container: Container, target: string): Container {
    const cflags = MUSL_TARGET_CFLAGS[target]
    if (cflags === undefined) return container
    return container.withEnvVariable(`CFLAGS_${target.replaceAll('-', '_')}`, cflags)
  }

  private withCargoTargetCache(container: Container, cacheVolume: string): Container {
    const options = EXCLUSIVE_CARGO_VOLUMES.includes(cacheVolume) ? { sharing: CacheSharingMode.Locked } : {}
    return container
      .withEnvVariable('NGG_CARGO_CACHE_TARGET', CARGO_TARGET_PATH)
      .withMountedCache(CARGO_TARGET_PATH, dag.cacheVolume(this.cargoTargetVolume(cacheVolume)), options)
      .withExec(['python3', CARGO_CONTENT_FRESHNESS, 'install'])
  }

  private muslContainer(source: Directory, target: string, cacheVolume: string, cargoJobs: number, crossTarget?: string): Container {
    const targetEnvironment = target.toUpperCase().replaceAll('-', '_')
    const packaged = dag.container({ platform: this.muslPlatform(target) })
      .from(MUSL_IMAGE)
      .withExec(['apk', 'add', '--no-cache', ...MUSL_PACKAGES, ...(crossTarget === undefined ? [] : DAEMON_CROSS_PACKAGES)])
      .withExec(['test', '-f', MUSL_COMPILER_ALLOCATOR])
      .withEnvVariable('LD_PRELOAD', MUSL_COMPILER_ALLOCATOR)
    let container = this.withMuslCFlags(this.withInstalledToolchain(packaged, source), target)
      .withEnvVariable('OPENSSL_STATIC', '1')
      .withEnvVariable('OPENSSL_NO_VENDOR', '1')
      .withEnvVariable('LIBZ_SYS_STATIC', '1')
      .withEnvVariable(`CARGO_TARGET_${targetEnvironment}_RUSTFLAGS`, MUSL_NATIVE_RUSTFLAGS)
      .withEnvVariable(`CARGO_TARGET_${targetEnvironment}_LINKER`, 'gcc')
      .withEnvVariable('CC', 'gcc')
      .withEnvVariable('AR', 'ar')
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(CARGO_CACHE_LOCK_LINKS)
      .withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))
    if (crossTarget !== undefined) container = this.withCrossToolchain(container, target, crossTarget)
    const mounted = container
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)
      .withMountedCache(CARGO_GIT_PATH, dag.cacheVolume(CARGO_GIT_VOLUME))
      .withDirectory('/src', source, { include: RUST_SOURCE })
      .withWorkdir('/src')
    return this.withCargoTargetCache(mounted, cacheVolume)
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${target}'`])
      .withEnvVariable('RUST_TEST_THREADS', String(sizeRustTestThreads(cargoJobs)))
  }

  private withCrossToolchain(container: Container, nativeTarget: string, crossTarget: string): Container {
    const targetEnvironment = crossTarget.replaceAll('-', '_')
    const zigTarget = MUSL_ZIG_TARGETS[crossTarget]
    if (zigTarget === undefined) throw new Error(MUSL_TARGET_UNSUPPORTED)
    return this.withMuslCFlags(container, crossTarget)
      .withExec(['python3', '-m', 'venv', '/opt/zig'])
      .withExec(['/opt/zig/bin/pip', 'install', `ziglang==${CLI_ZIG_VERSION}`])
      .withExec(['rustup', 'target', 'add', crossTarget])
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_ONLINE_VALUE)
      .withExec(['cargo', 'install', '--locked', '--version', CLI_ZIGBUILD_VERSION, '--target', nativeTarget, 'cargo-zigbuild'])
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)
      .withEnvVariable('CARGO_ZIGBUILD_PYTHON_PATH', '/opt/zig/bin/python')
      .withFile(DAEMON_ZIG_CC, dag.directory().withNewFile(DAEMON_ZIG_CC_FILE, `#!/bin/sh
exec cargo-zigbuild zig cc -- -target ${zigTarget} "$@"
`).file(DAEMON_ZIG_CC_FILE))
      .withExec(['chmod', DAEMON_ZIG_CC_MODE, DAEMON_ZIG_CC])
      .withEnvVariable(`CC_${targetEnvironment}`, DAEMON_ZIG_CC)
      .withEnvVariable(`AR_${targetEnvironment}`, 'ar')
      .withEnvVariable(`CARGO_TARGET_${targetEnvironment.toUpperCase()}_LINKER`, DAEMON_ZIG_CC)
      .withEnvVariable(`CARGO_TARGET_${targetEnvironment.toUpperCase()}_RUSTFLAGS`, '-C target-feature=+crt-static')
      .withEnvVariable('OPENSSL_NO_VENDOR', DAEMON_OPENSSL_VENDOR_ENABLED)
  }

  @func()
  async daemonBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, devGuestPins?: File, buildCommit: string = ''): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.daemonBuildBody(source, target, devGuestPins, buildCommit)
  }

  private async daemonBuildBody(source: Directory, target: string, devGuestPins?: File, buildCommit: string = ''): Promise<Directory> {
    this.muslPlatform(target)
    const nativeTarget = await this.nativeMuslTarget()
    const cross = target !== nativeTarget
    const merged = !cross && devGuestPins === undefined
    const profile = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_PROFILE
    const output = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_OUTPUT
    const buildOutput = `${CARGO_TARGET_PATH}/${target}/${output}`
    const nativeCache = `${DAEMON_CACHE_PREFIX}-${nativeTarget}-${nativeTarget}-${DAEMON_RELEASE_CACHE}`
    const crossCache = `${DAEMON_CACHE_PREFIX}-${nativeTarget}-${target}-${DAEMON_RELEASE_CACHE}`
    const nativeContainer = this.muslContainer(source, nativeTarget, nativeCache, await this.probedCargoJobs(source), cross ? target : undefined)
    const { linkJobs } = await this.probedReleaseSizing(source)
    const nativeVerifier = (merged ? nativeContainer.with(withBuildCommit(buildCommit)) : nativeContainer)
      .withExec(['sh', '-ec', releaseDaemonPasses(nativeTarget, linkJobs, merged)])
      .withExec(['install', '-D', `${CARGO_TARGET_PATH}/${nativeTarget}/${DAEMON_RELEASE_PROFILE}/verify_daemon_bundle`, DAEMON_VERIFY_TOOL])
    const base = cross ? this.withCargoTargetCache(nativeVerifier, crossCache) : nativeVerifier
    let builder = base
    if (!merged) {
      builder = builder
        .with(withBuildCommit(buildCommit))
        .with(withDevGuestPins(devGuestPins))
        .withExec([...CARGO_SNAPSHOT, cross ? 'zigbuild' : 'build', '--locked', '--profile', profile, '-p', DAEMON_PACKAGE, '--bin', DAEMON_BINARY, '--target', target, ...(cross ? ['--features', DAEMON_MUSL_CROSS_FEATURE] : [])])
    }
    builder = builder
      .withExec(['mkdir', '/bundle'])
      .withExec(['cp', `${buildOutput}/${DAEMON_BINARY}`, `/bundle/${DAEMON_BINARY}`])
    const runtime = dag.container({ platform: this.muslPlatform(target) })
      .from(MUSL_RUNTIME_IMAGE)
      .withDirectory('/bundle', builder.directory('/bundle'))
      .withExec(['timeout', DAEMON_PROBE_TIMEOUT_SECONDS, `/bundle/${DAEMON_BINARY}`, '--probe'])
    const probeOutput = await runtime.stdout()
    const validator = dag.container({ platform: await dag.defaultPlatform() })
      .from(MUSL_RUNTIME_IMAGE)
      .withExec(['apk', 'add', '--no-cache', 'python3'])
      .withDirectory(DAEMON_STAGED_BUNDLE, runtime.directory('/bundle'))
      .withExec(['cp', '-R', DAEMON_STAGED_BUNDLE, '/bundle'])
      .withFile('/verify_daemon_bundle', nativeVerifier.file(DAEMON_VERIFY_TOOL))
      .withFile('/daemon_bundle.py', source.file('tools/ci/daemon_bundle.py'))
      .withFile('/Cargo.toml', source.file('Cargo.toml'))
      .withFile('/probe.json', dag.directory().withNewFile('probe.json', probeOutput).file('probe.json'))
      .withFile(DAEMON_EXPECTED_GUEST_PINS_PATH, devGuestPins === undefined ? source.file(DAEMON_RELEASE_GUEST_PINS_SOURCE) : devGuestPins)
      .withExec(['python3', '/daemon_bundle.py', '/bundle', target, '/Cargo.toml', '/verify_daemon_bundle', '/probe.json', DAEMON_EXPECTED_GUEST_PINS_PATH])
    await timedStep(`daemon-${target}`, () => validator.sync())
    return validator.directory('/bundle')
  }

  private async nativeDaemonProbeArtifacts(source: Directory, nativeTarget: string, buildCommit: string, cargoJobs: number = AUTO_SIZING, bounded: (container: Container) => Container = container => container): Promise<{ verifier: File, daemon: File }> {
    const nativeCache = `${DAEMON_CACHE_PREFIX}-${nativeTarget}-${nativeTarget}-${DAEMON_RELEASE_CACHE}`
    const built = `${CARGO_TARGET_PATH}/${nativeTarget}/${DAEMON_RELEASE_PROFILE}`
    const { linkJobs } = await this.probedReleaseSizing(source)
    const container = bounded(this.muslContainer(source, nativeTarget, nativeCache, await this.probedCargoJobs(source, cargoJobs)))
      .with(withBuildCommit(buildCommit))
      .withExec(['sh', '-ec', [
        releaseDaemonPasses(nativeTarget, linkJobs, true),
        `install -D ${built}/verify_daemon_bundle ${DAEMON_VERIFY_TOOL}`,
        `install -D ${built}/${DAEMON_BINARY} ${DAEMON_NATIVE_PROBE_TOOL}`,
      ].join('\n')])
    return { verifier: container.file(DAEMON_VERIFY_TOOL), daemon: container.file(DAEMON_NATIVE_PROBE_TOOL) }
  }

  @func()
  async muslClippy(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = 0): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.muslClippyBody(source, runId, cargoJobs)
  }

  private async muslClippyBody(source: Directory, runId: string = '', cargoJobs: number = 0, rustcTokens?: number): Promise<string> {
    const jobs = await this.probedCargoJobs(source, cargoJobs)
    const lint = this.muslContainer(source, MUSL_LINT_TARGET, `${DAEMON_CACHE_PREFIX}-${MUSL_LINT_TARGET}-${DAEMON_CHECK_CACHE}`, jobs)
    return this.withRustcTokens(this.withLaneRunId(lint, runId), rustcTokens, MUSL_SHARD_RUSTC_TOKENS_VOLUME)
      .with(yieldingRustc)
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '-p', DAEMON_PACKAGE, '--all-targets', '--keep-going', '--target', MUSL_LINT_TARGET, ...CLIPPY_DENY_WARNINGS])
      .withExec([...LANE_POPULATION, LANE_POPULATION_GATED, MUSL_GATED_TEST_SOURCE, '--locked', '-p', DAEMON_PACKAGE, '--all-targets', '--target', MUSL_LINT_TARGET, '--message-format=json', '--', '-D', 'warnings'])
      .stdout()
  }

  private async nativeMuslTarget(): Promise<string> {
    const target = MUSL_NATIVE_TARGETS[await dag.defaultPlatform()]
    if (target === undefined) throw new Error(MUSL_TARGET_UNSUPPORTED)
    return target
  }

  private daemonArtifactTestArguments(name: string, target: string): string[] {
    const testArgs = name === DAEMON_ARTIFACT_SHARED_TYPES
      ? ['--test', DAEMON_ARTIFACT_SHARED_TYPES_TARGET, '--no-fail-fast', '--', `${DAEMON_ARTIFACT_TEST}::`]
      : ['--test', DAEMON_ARTIFACT_TEST, '--no-fail-fast']
    return [...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', ...MUSL_TEST_PACKAGES, '--target', target, ...testArgs]
  }

  @func()
  async muslDaemonTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = 0): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.muslDaemonTestsBody(source, runId, cargoJobs)
  }

  private async muslDaemonTestsBody(source: Directory, runId: string = '', cargoJobs: number = 0, rustcTokens?: number): Promise<string> {
    const target = await this.nativeMuslTarget()
    const capacity = await this.engineCapacity(source)
    const jobs = sizeGate(capacity, cargoJobs).cargoJobs
    const bounded = (container: Container): Container => this.withRustcTokens(container, rustcTokens, MUSL_SHARD_RUSTC_TOKENS_VOLUME)
    const shipped = (await this.nativeDaemonProbeArtifacts(source, target, '', jobs, bounded)).daemon
    const container = this.muslContainer(source, target, `${DAEMON_CACHE_PREFIX}-${target}-${DAEMON_TEST_CACHE}`, jobs)
    const tests = bounded(this.withLaneRunId(container, runId))
      .withEnvVariable(SHIPPED_DAEMON_VARIABLE, DAEMON_NATIVE_PROBE_TOOL)
      .withEnvVariable('CARGO_PROFILE_TEST_DEBUG', MUSL_DAEMON_TEST_DEBUG)
      .withEnvVariable('CARGO_PROFILE_TEST_STRIP', MUSL_DAEMON_TEST_STRIP)
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', ...MUSL_TEST_PACKAGES, '--target', target, ...[...MUSL_DAEMON_TESTS, DAEMON_ARTIFACT_SHARED_TYPES_TARGET, DAEMON_ARTIFACT_TEST].flatMap(name => ['--test', name]), '--no-run'])
    await Promise.all([timedStep(`shipped-daemon-${target}`, () => shipped.sync()), timedStep(`daemon-test-build-${target}`, () => tests.sync())])
    return tests
      .withFile(DAEMON_NATIVE_PROBE_TOOL, shipped)
      .withExec([...LANE_POPULATION, LANE_POPULATION_PLATFORM, target, MUSL_POPULATION_SOURCES.join(POPULATION_SOURCE_SEPARATOR), '--locked', ...MUSL_TEST_PACKAGES, '--target', target, ...MUSL_DAEMON_TESTS.flatMap(name => ['--test', name]), '--no-fail-fast'])
      .withExec(this.daemonArtifactTestArguments(DAEMON_ARTIFACT_SHARED_TYPES, target))
      .withExec(this.daemonArtifactTestArguments(DAEMON_ARTIFACT_REMOTE, target))
      .stdout()
  }

  @func()
  async remoteLiveTestBin(@argument({ ignore: SOURCE_IGNORE }) source: Directory, testName: string, arch: string = 'native'): Promise<File> {
    await this.fetchCargoRegistry(source)
    return this.remoteLiveTestBinBody(source, testName, arch)
  }

  private async remoteLiveTestBinBody(source: Directory, testName: string, arch: string = 'native'): Promise<File> {
    const builder = (await this.testBinaryRustContainer(source, arch))
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', REMOTE_LIVE_PACKAGE, '--test', testName, '--no-run', '--message-format=json'])
    const executablePath = remoteLiveTestExecutablePath(await builder.stdout(), testName)
    const bundlePath = `/bundle/${testName}`
    const bundle = builder.withExec(['install', '-D', executablePath, bundlePath])
    await bundle.sync()
    return bundle.file(bundlePath)
  }

  @func()
  async microvmMeasurementTestBin(@argument({ ignore: SOURCE_IGNORE }) source: Directory, arch: string = 'native'): Promise<File> {
    await this.fetchCargoRegistry(source)
    return this.microvmMeasurementTestBinBody(source, arch)
  }

  private async microvmMeasurementTestBinBody(source: Directory, arch: string = 'native'): Promise<File> {
    const target = arch === 'native' ? await this.nativeMuslTarget() : MUSL_TEST_TARGETS[arch]
    if (target === undefined) throw new Error(TEST_BINARY_ARCH_UNSUPPORTED)
    const builder = this.muslContainer(source, target, `${CARGO_CACHE_PREFIX}-microvm-measurement-${target}`, await this.probedCargoJobs(source))
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', MICROVM_MEASUREMENT_PACKAGE, '--test', MICROVM_MEASUREMENT_TEST, '--target', target, '--no-run', '--message-format=json'])
    const executablePath = remoteLiveTestExecutablePath(await builder.stdout(), MICROVM_MEASUREMENT_TEST)
    const bundlePath = `/bundle/${MICROVM_MEASUREMENT_TEST}`
    const bundle = builder
      .withFile('/verify_static_elf.py', source.file('tools/ci/verify_static_elf.py'))
      .withExec(['python3', '/verify_static_elf.py', executablePath, target])
      .withExec(['install', '-D', executablePath, bundlePath])
    await bundle.sync()
    return bundle.file(bundlePath)
  }

  @func()
  async microvmMeasurementMacosTestBin(@argument({ ignore: SOURCE_IGNORE }) source: Directory, macosSdk: Directory): Promise<File> {
    await this.fetchCargoRegistry(source)
    return this.microvmMeasurementMacosTestBinBody(source, macosSdk)
  }

  private async microvmMeasurementMacosTestBinBody(source: Directory, macosSdk: Directory): Promise<File> {
    const cargoJobs = await this.probedCargoJobs(source)
    const builder = dag.container().from(RUST_IMAGE)
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'python3-venv', 'perl', 'make', 'pkg-config', 'cmake', 'file'])
      .withExec(['python3', '-m', 'venv', '/opt/zig'])
      .withExec(['/opt/zig/bin/pip', 'install', `ziglang==${CLI_ZIG_VERSION}`])
      .withFile(`${TOOLCHAIN_PATH}/${TOOLCHAIN_FILE}`, source.file(TOOLCHAIN_FILE))
      .withWorkdir(TOOLCHAIN_PATH)
      .withExec(['python3', '-c', `import subprocess, tomllib; config = tomllib.load(open('rust-toolchain.toml', 'rb'))['toolchain']; subprocess.run(['rustup', 'toolchain', 'install', config['channel'], '--profile', config['profile'], '--target', '${CLI_MACOS_TARGET}'], check=True)`])
      .withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)
      .withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))
      .withExec(['cargo', 'install', '--locked', '--version', CLI_ZIGBUILD_VERSION, 'cargo-zigbuild'])
      .withEnvVariable('CARGO_ZIGBUILD_PYTHON_PATH', '/opt/zig/bin/python')
      .withEnvVariable('SDKROOT', '/opt/macos-sdk')
      .withEnvVariable('MACOSX_DEPLOYMENT_TARGET', MACOS_DEPLOYMENT_TARGET)
      .withEnvVariable('OPENSSL_STATIC', '1')
      .withEnvVariable('LIBZ_SYS_STATIC', '1')
      .withMountedDirectory('/opt/macos-sdk', macosSdk)
      .withExec(['sh', '-ec', 'test -f "$SDKROOT/usr/include/stdio.h" && test -f "$SDKROOT/usr/lib/libSystem.tbd"'])
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(CARGO_CACHE_LOCK_LINKS)
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)
      .withMountedCache(CARGO_GIT_PATH, dag.cacheVolume(CARGO_GIT_VOLUME))
      .withWorkdir('/src')
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: RUST_SOURCE }))
      .withExec(['cargo', 'zigbuild', '--locked', '-p', MICROVM_MEASUREMENT_PACKAGE, '--test', MICROVM_MEASUREMENT_TEST, '--target', CLI_MACOS_TARGET, '--message-format=json'])
    const executablePath = remoteLiveTestExecutablePath(await builder.stdout(), MICROVM_MEASUREMENT_TEST)
    const bundlePath = `/bundle/${MICROVM_MEASUREMENT_TEST}`
    const bundle = builder
      .withExec(['sh', '-ec', `file '${executablePath}' | grep -E 'Mach-O 64-bit (arm64|aarch64) executable'`])
      .withExec(['install', '-D', executablePath, bundlePath])
    await bundle.sync()
    return bundle.file(bundlePath)
  }

  @func()
  async e2eFixtureBin(@argument({ ignore: SOURCE_IGNORE }) source: Directory, arch: string = 'native'): Promise<File> {
    await this.fetchCargoRegistry(source)
    return this.e2eFixtureBinBody(source, arch)
  }

  private async e2eFixtureBinBody(source: Directory, arch: string = 'native'): Promise<File> {
    const builder = (await this.testBinaryRustContainer(source, arch))
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', E2E_FIXTURE_PACKAGE, '--bin', E2E_FIXTURE_BINARY])
      .withExec(['install', '-D', `target/debug/${E2E_FIXTURE_BINARY}`, `/e2e-output/${E2E_FIXTURE_BINARY}`])
    return builder.file(`/e2e-output/${E2E_FIXTURE_BINARY}`)
  }

  private async testBinaryRustContainer(source: Directory, arch: string): Promise<Container> {
    if (arch !== 'native' && !TEST_BINARY_ARCHITECTURES.includes(arch)) throw new Error(TEST_BINARY_ARCH_UNSUPPORTED)
    const platform = arch === 'native' ? await dag.defaultPlatform() : TEST_BINARY_PLATFORMS[arch]
    if (platform === undefined) throw new Error(TEST_BINARY_ARCH_UNSUPPORTED)
    const cache = `${CARGO_CACHE_PREFIX}-test-binaries-${arch}`
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source), cache, platform)
  }

  private withInstalledToolchain(container: Container, source: Directory): Container {
    return container
      .withFile(`${TOOLCHAIN_PATH}/${TOOLCHAIN_FILE}`, source.file(TOOLCHAIN_FILE))
      .withWorkdir(TOOLCHAIN_PATH)
      .withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)
      .withExec(['rustup', 'component', 'add', 'rustfmt', 'clippy'])
      .withExec(['cargo', '--version'])
  }

  private rustToolchainContainer(source: Directory, cargoJobs: number, cacheVolume: string = CARGO_TARGET_VOLUME, platform?: Platform): Container {
    const packaged = (platform === undefined ? dag.container() : dag.container({ platform }))
      .from(RUST_IMAGE)
      .withExec(['apt-get', 'update'])
      .withExec([
        'apt-get',
        'install',
        '-y',
        'libssl-dev',
        ...GPUI_LINUX_PACKAGES,
        'clang',
        MOLD_PACKAGE,
        'pkg-config',
        'python3',
        'python3-yaml',
      ])
    const container = this.withInstalledToolchain(packaged, source)
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(CARGO_CACHE_LOCK_LINKS)
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)
      .withMountedCache(CARGO_GIT_PATH, dag.cacheVolume(CARGO_GIT_VOLUME))
      .withWorkdir('/src')
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: RUST_SOURCE }))
    return this.withCargoTargetCache(container, cacheVolume)
      .withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))
      .withEnvVariable('RUST_TEST_THREADS', String(sizeRustTestThreads(cargoJobs)))
  }

  private withRustcTokens(container: Container, tokens: number | undefined, volume: string = RUSTC_TOKENS_VOLUME): Container {
    if (tokens === undefined) return container
    return container
      .withMountedCache(RUSTC_TOKENS_PATH, dag.cacheVolume(this.cargoTargetVolume(volume)))
      .withEnvVariable('NGG_RUSTC_TOKEN_DIRECTORY', RUSTC_TOKENS_PATH)
      .withEnvVariable('NGG_RUSTC_TOKENS', String(tokens))
      .withEnvVariable('RUSTC_WRAPPER', RUSTC_TOKENS_WRAPPER)
  }

  private withGnuGateLinker(container: Container): Container {
    let gate = container
    for (const target of GNU_RUST_TARGETS) {
      gate = gate
        .withEnvVariable(`CARGO_TARGET_${target}_LINKER`, 'clang')
        .withEnvVariable(`CARGO_TARGET_${target}_RUSTFLAGS`, '-C link-arg=-fuse-ld=mold')
    }
    return gate
  }

  private rustTestContainer(container: Container): Container {
    let tests = container.withEnvVariable('RUST_TEST_USER', RUST_TEST_USER)
      .withEnvVariable('RUST_TEST_HOME', RUST_TEST_HOME)
      .withExec(['useradd', '--system', '--create-home', RUST_TEST_USER])
      .withExec(['chown', RUST_TEST_USER, CARGO_TARGET_PATH])
      .withExec(['mkdir', '-p', CARGO_TARGET_TMP_PATH])
      .withExec(['chown', '-R', RUST_TEST_USER, CARGO_TARGET_TMP_PATH])
      .withExec(['runuser', '-u', RUST_TEST_USER, '--', 'env', `HOME=${RUST_TEST_HOME}`, 'git', 'config', '--global', 'user.name', RUST_TEST_GIT_NAME])
      .withExec(['runuser', '-u', RUST_TEST_USER, '--', 'env', `HOME=${RUST_TEST_HOME}`, 'git', 'config', '--global', 'user.email', RUST_TEST_GIT_EMAIL])
    for (const target of GNU_RUST_TARGETS) {
      tests = tests.withEnvVariable(`CARGO_TARGET_${target}_RUNNER`, RUST_TEST_RUNNER)
    }
    return tests
  }

  private gitCredentialBinary(): Directory {
    return dag.container().from(RUST_IMAGE)
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'ca-certificates', 'curl', 'make', 'gcc', 'zlib1g-dev'])
      .withExec(['curl', '-fsSLo', GIT_CREDENTIAL_ARCHIVE, GIT_CREDENTIAL_SOURCE])
      .withExec(['sh', '-ec', `printf '%s  %s\n' '${GIT_CREDENTIAL_SHA256}' '${GIT_CREDENTIAL_ARCHIVE}' | sha256sum -c -`])
      .withExec(['tar', '-xzf', GIT_CREDENTIAL_ARCHIVE, '-C', '/tmp'])
      .withWorkdir(`/tmp/git-${GIT_CREDENTIAL_VERSION}`)
      .withExec(['make', '-j2', 'NO_CURL=Yes', 'NO_EXPAT=Yes', 'NO_GETTEXT=Yes', 'NO_TCLTK=Yes', 'NO_PERL=Yes', 'NO_OPENSSL=Yes', 'git'])
      .withExec(['install', '-D', 'git', `${GIT_CREDENTIAL_PREFIX}/bin/git`])
      .directory(GIT_CREDENTIAL_PREFIX)
  }

  @func()
  async gitCredentialAttributes(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = 0): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.gitCredentialAttributesBody(source, runId, cargoJobs)
  }

  private async gitCredentialAttributesBody(source: Directory, runId: string = '', cargoJobs: number = 0, rustcTokens?: number): Promise<string> {
    const command = [
      `PATH=${GIT_CREDENTIAL_PREFIX}/bin:$PATH`,
      'export PATH',
      `test "$(git --version)" = "git version ${GIT_CREDENTIAL_VERSION}"`,
      `exec ${[...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers', '--test', 'providers_integration', '--no-fail-fast', '--', `${GIT_CREDENTIAL_TEST}::`].join(' ')}`,
    ].join('; ')
    const rust = this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs), CARGO_GIT_CREDENTIAL_VOLUME)
    return this.withRustcTokens(this.withLaneRunId(this.withGnuGateLinker(rust), runId), rustcTokens, MUSL_SHARD_RUSTC_TOKENS_VOLUME)
      .with(yieldingRustc)
      .withDirectory(GIT_CREDENTIAL_PREFIX, this.gitCredentialBinary())
      .withExec(['sh', '-ec', command])
      .stdout()
  }

  @func()
  async cargoLock(@argument({ ignore: SOURCE_IGNORE }) source: Directory, workspacePath: string = ''): Promise<File> {
    return this.cargoLockBody(source, workspacePath)
  }

  private async cargoLockBody(source: Directory, workspacePath: string): Promise<File> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withoutEnvVariable(CARGO_NET_OFFLINE)
      .withWorkdir(`/src/${workspacePath}`)
      .withExec(['cargo', 'update', '--workspace'])
      .withExec([
        'sh',
        '-ec',
        `test -s ${CARGO_LOCKFILE} || { echo 'Cargo.lock: generation produced no nonempty lockfile' >&2; exit 1; }`,
      ])
      .withExec([
        'sh',
        '-ec',
        "cargo metadata --locked --format-version 1 > /dev/null || { echo 'Cargo.lock: lockfile does not satisfy workspace manifests or dependency resolution failed' >&2; exit 1; }",
      ])
      .file(`/src/${workspacePath}/${CARGO_LOCKFILE}`)
  }

  @func()
  async fmtCheck(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.fmtCheckBody(source)
  }

  private async fmtCheckBody(source: Directory): Promise<string> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source)).withExec(['cargo', 'fmt', '--all', '--', '--check']).stdout()
  }

  @func()
  async fmt(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.fmtBody(source)
  }

  private async fmtBody(source: Directory): Promise<Directory> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source)).withExec(['cargo', 'fmt', '--all']).directory('/src')
  }

  @func()
  async clippy(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.clippyBody(source)
  }

  private async clippyBody(source: Directory): Promise<string> {
    return clippyProduction(this.withGnuGateLinker(this.rustToolchainContainer(source, await this.probedCargoJobs(source)))
      .withExec(CLIPPY_ALL_TARGETS))
      .stdout()
  }

  @func()
  async test(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.testBody(source)
  }

  private async testBody(source: Directory): Promise<string> {
    const jobs = await this.probedCargoJobs(source)
    const prepared = this.withGnuGateLinker(this.rustToolchainContainer(source, jobs, CARGO_SHARDED_TEST_VOLUME))
      .withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'workspace', JSON.stringify(ROOT_ONLY_TESTS)])
      .withExec(['python3', SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST])
    const unprivileged = this.rustTestContainer(prepared)
      .withExec([...LANE_POPULATION, 'consolidated', RUST_TEST_MANIFEST])
    const shards = await this.runPreparedTestShards(unprivileged, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, jobs, VERIFY_TIMEOUT_MS)
    const docs = await unprivileged
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '--workspace', '--doc', '--no-fail-fast', '--', ...ROOT_ONLY_SKIP_ARGS])
      .stdout()
    return `${shards}\n${docs}`
  }

  @func()
  async packageTests(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    packageName: string,
    testTarget: string,
    filter: string = '',
  ): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.packageTestsBody(source, packageName, testTarget, filter)
  }

  private async packageTestsBody(
    source: Directory,
    packageName: string,
    testTarget: string,
    filter: string = '',
  ): Promise<string> {
    const invocation = this.packageTestInvocation(packageName, testTarget, filter)
    let container = this.withGnuGateLinker(this.rustToolchainContainer(source, await this.probedCargoJobs(source), CARGO_SHARDED_TEST_VOLUME))
    if (invocation.rootTests.length > 0) {
      container = container
        .withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'package', packageName, testTarget, JSON.stringify(invocation.rootTests)])
        .withExec(['python3', SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST])
    }
    const prepared = this.withStructuralHelper(this.rustTestContainer(container))
    const recorded = invocation.command[1] === PACKAGE_TEST_RUNNER
    return (recorded
      ? prepared
        .withEnvVariable(PACKAGE_TEST_COPY_ROOT_VARIABLE, PACKAGE_TEST_COPY_ROOT)
        .withExec(['python3', PACKAGE_TEST_RUNNER, PACKAGE_TEST_BUILD, packageName])
      : prepared)
      .withExec(invocation.command)
      .stdout()
  }

  private packageTestInvocation(packageName: string, testTarget: string, filter: string = '') {
    const rootTests = rootOnlyTests(packageName, target => target === testTarget)
    const rootOnlyTarget = rootTests.length > 0
    const rootSkips = rootTests.map(test => test.name)
    const resourceBootstrapTest = packageName === REMOTE_LIVE_PACKAGE && testTarget === REMOTE_BOOTSTRAP_TEST
    const filterArgs = rootOnlyTarget
      ? ['--', ...(filter.length === 0 ? [] : [filter]), ...rootSkips.flatMap(name => ['--skip', name])]
      : resourceBootstrapTest ? ['--', ...(filter.length === 0 ? [] : [filter]), '--test-threads=1']
      : filter.length === 0 ? [] : ['--', filter]
    const command = filter.length === 0 && !resourceBootstrapTest
      ? ['python3', PACKAGE_TEST_RUNNER, packageName, testTarget, ...(rootSkips.length === 0 ? [] : ['--', ...rootSkips])]
      : [...CARGO_SNAPSHOT, 'test', '--locked', '-p', packageName, '--test', testTarget, ...filterArgs]
    return { command, rootTests }
  }

  private withStructuralHelper(container: Container): Container {
    return container
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', 'engine-git', '--bin', STRUCTURAL_HELPER])
      .withExec(['test', '-x', `target/debug/${STRUCTURAL_HELPER}`])
  }

  @func()
  async soak(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    packageName: string,
    filter: string = '',
    runs: number = 0,
    runId: string = '',
  ): Promise<string> {
    if (!PACKAGE_NAME_PATTERN.test(packageName)) throw new Error('SOAK_PACKAGE must be a package name')
    if (!Number.isSafeInteger(runs) || runs < 1 || runs > MAX_SOAK_RUNS) throw new Error('SOAK_RUNS must be a positive 32-bit integer')
    if (filter.startsWith('-') || /[\u0000-\u001f\u007f]/.test(filter)) throw new Error('SOAK_FILTER must be a test name substring')
    if (runId.length === 0) throw new Error('soak run ID is required')
    await this.fetchCargoRegistry(source)
    const container = this.rustTestContainer(this.withGnuGateLinker(this.rustToolchainContainer(source, await this.probedCargoJobs(source))))
      .withEnvVariable(LANE_RUN_ID_VARIABLE, runId)
    return this.withStructuralHelper(container)
      .withExec(['python3', SOAK_SCRIPT, 'build', packageName])
      .withExec(['python3', SOAK_SCRIPT, 'run', packageName, String(runs), filter, JSON.stringify(ROOT_ONLY_TESTS)])
      .stdout()
  }

  @func()
  async cargoSnapshotTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.cargoSnapshotTestsBody(source, runId)
  }

  private async cargoSnapshotTestsBody(source: Directory, runId: string): Promise<string> {
    if (runId.length === 0) throw new Error('Cargo snapshot acceptance run ID is required')
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withEnvVariable('NGG_CARGO_REAL_ACCEPTANCE', '1')
      .withEnvVariable('NGG_CARGO_REAL_RUN_ID', runId)
      .withExec(['python3', 'tools/ci/acceptance/cargo_snapshot_real.py'])
      .stdout()
  }

  @func()
  async reviewIntegrationTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.reviewIntegrationTestsBody(source, runId)
  }

  private async reviewIntegrationTestsBody(source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source)), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'engine-git', '--test', 'engine_git_integration', '--no-fail-fast', '--', 'local_pull_request::', 'review_diff_evidence::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers', '--test', 'providers_integration', '--no-fail-fast', '--', 'providers_stack_retarget::', 'review_capture::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'review-analysis', '--test', 'reconciliation', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'store', '--test', 'store_integration', '--no-fail-fast', '--', 'sql_review_analysis::'])
      .stdout()
  }

  @func()
  async reviewScaleTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source)), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_EXPECTED_TEST_COUNT, REVIEW_SCALE_TEST_COUNT,
        '--locked', '-p', 'review-analysis', '--test', 'analysis_scale', '--',
        'records_authoritative_diff_for_bounded_review_inventory'])
      .stdout()
  }

  @func()
  async storeSqlTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.storeSqlTestsBody(source)
  }

  private async storeSqlTestsBody(source: Directory): Promise<string> {
    return this.rustTestContainer(this.rustToolchainContainer(source, await this.probedCargoJobs(source)))
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'store',
        '--test', 'store_integration', '--no-fail-fast', '--',
        'sql_pull_request_sync::', 'sql_roundtrip::', 'sql_types::', 'sql_permissions::',
        'sql_worker::', 'sql_invariants::', '--skip', ROOT_OWNERSHIP_TEST,
        'sql_review_analysis::'])
      .stdout()
  }

  @func()
  async leaseContracts(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.leaseContractsBody(source)
  }

  private async leaseContractsBody(source: Directory): Promise<string> {
    return this.rustTestContainer(this.rustToolchainContainer(source, await this.probedCargoJobs(source)))
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'agents', '--test', 'lease_control', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'agent-mcp', '--test', 'agent_mcp_integration', '--no-fail-fast'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'shared-types', '--test', 'shared_types_integration', '--', 'agent_lease_advisory::'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'workspace-runtime', '--test', 'workspace_runtime_integration', '--no-fail-fast', '--', 'lease_gate::', 'mutations::', 'guarded_transport::', 'dependency_boundary::'])
      .stdout()
  }

  private async runPreparedTestShards(prepared: Container, manifest: string, requestedCount: number, cargoJobs: number, timeoutMs: number, runCargo: <T>(run: () => Promise<T>) => Promise<T> = run => run(), processConcurrency?: number): Promise<string> {
    const inventory = JSON.parse(await runCargo(() => prepared.file(manifest).contents())) as { mode: string, selected: number, serialSelected: number, selectedBinaries: number, binaries: unknown[] }
    if (!Number.isSafeInteger(inventory.selected) || inventory.selected < 1
      || !Number.isSafeInteger(inventory.serialSelected) || inventory.serialSelected < 1
      || inventory.serialSelected >= inventory.selected
      || !Number.isSafeInteger(inventory.selectedBinaries) || inventory.selectedBinaries < 1
      || inventory.mode !== 'workspace'
      || !Array.isArray(inventory.binaries) || inventory.selectedBinaries > inventory.binaries.length) {
      throw new Error('invalid shard inventory')
    }
    const count = Math.min(requestedCount, inventory.selectedBinaries)
    const concurrentShards = Math.min(count, processConcurrency ?? cargoJobs, MAX_CONCURRENT_TEST_SHARDS, cargoJobs * SHARD_TEST_THREAD_JOB_FACTOR)
    const testThreads = processConcurrency === undefined || concurrentShards > 1 ? sizeRustTestThreads(cargoJobs * SHARD_TEST_THREAD_JOB_FACTOR, concurrentShards) : sizeRustTestThreads(cargoJobs)
    const frozen = prepared.withoutMount(CARGO_TARGET_PATH)
      .withoutEnvVariable('RUSTC_WRAPPER')
      .withDirectory(CARGO_TARGET_PATH, prepared.directory(`${SHARDED_TEST_COPY_ROOT}/${inventory.mode}`))
      .withExec(['chown', '-R', RUST_TEST_USER, CARGO_TARGET_PATH])
    const shardContainers = Array.from({ length: count }, (_, index) => frozen.withEnvVariable('RUST_TEST_THREADS', String(testThreads))
      .withExec(['python3', SHARDED_CARGO_TESTS, 'run', manifest, String(index), String(count)]))
    const executedRecords: Directory[] = []
    const output = await verifyLanes(shardContainers.map((shard, index) => ({
      name: `shard-${index}`,
      run: async () => {
        const stdout = await runCargo(() => shard.stdout())
        executedRecords.push(await shard.directory(EXECUTED_DIRECTORY).sync())
        return stdout
      },
    })), { maxConcurrent: concurrentShards, reportAll: true, timeoutMs })
    const populations = [...output.matchAll(/^LANE_POPULATION shard=(\d+) selected=(\d+) accounted=(\d+) passed=(\d+) ignored=(\d+) binaries=(\d+)$/gm)]
    if (populations.length !== count
      || new Set(populations.map(population => Number(population[1]))).size !== count
      || populations.some(population => Number(population[2]) < 1
        || Number(population[3]) !== Number(population[2])
        || Number(population[4]) + Number(population[5]) !== Number(population[3])
        || Number(population[6]) < 1)
      || populations.reduce((total, population) => total + Number(population[3]), 0) !== inventory.selected - inventory.serialSelected) {
      throw new Error('shard populations do not equal the discovered test inventory')
    }
    const serialContainer = frozen.withExec(['python3', SHARDED_CARGO_TESTS, 'run-serial', manifest])
    const serial = await runCargo(() => serialContainer.stdout())
    const serialPopulation = [...serial.matchAll(/^LANE_POPULATION serial selected=(\d+) accounted=(\d+) passed=(\d+) ignored=(\d+)$/gm)]
    if (serialPopulation.length !== 1
      || Number(serialPopulation[0][1]) !== inventory.serialSelected
      || Number(serialPopulation[0][2]) !== inventory.serialSelected
      || Number(serialPopulation[0][3]) + Number(serialPopulation[0][4]) !== inventory.serialSelected) {
      throw new Error('serial budget population does not equal the discovered inventory')
    }
    executedRecords.push(await serialContainer.directory(EXECUTED_DIRECTORY).sync())
    if (executedRecords.length !== count + 1) throw new Error('executed records missing for a shard')
    await executedRecords.reduce((container, records) => container.withDirectory(EXECUTED_DIRECTORY, records), frozen)
      .withExec(['python3', SHARDED_CARGO_TESTS, 'check-executed', manifest, EXECUTED_DIRECTORY]).stdout()
    return `${output}\n${serial}`
  }

  @func()
  async reviewContracts(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.reviewContractsBody(source)
  }

  private async reviewContractsBody(source: Directory): Promise<string> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'shared-types', '--test', 'shared_types_integration', '--no-fail-fast', '--', 'local_review::', 'repository_provider_link::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'shared-errors', '--test', 'shared_errors_integration', '--no-fail-fast', '--', 'lease_settlement::'])
      .stdout()
  }

  @func()
  async watchRecoveryTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.watchRecoveryTestsBody(source, runId)
  }

  private async watchRecoveryTestsBody(source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source)), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'engine-git', '--test', 'engine_git_integration', '--no-fail-fast', '--', 'watch_paths_recovery_roots::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'workspace-runtime', '--test', 'workspace_runtime_integration', '--no-fail-fast', '--', 'repository_watch::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'daemon-binding', '--test', 'pull_watch_recovery', '--no-fail-fast'])
      .stdout()
  }

  private withLaneRunId(container: Container, runId: string): Container {
    return runId.length === 0 ? container : container.withEnvVariable(LANE_RUN_ID_VARIABLE, runId)
  }

  @func()
  async daemonLifecycleTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.daemonLifecycleTestsBody(source, runId)
  }

  private async daemonLifecycleTestsBody(source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source)), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', DAEMON_PACKAGE, '--test', 'daemon_unit', '--test', 'owned_process', '--test', 'process', '--test', 'prepare_bootstrap', '--test', 'probe', '--test', 'dependency_boundary', '--test', 'verify_daemon_bundle', '--test', 'run_host', '--no-fail-fast'])
      .stdout()
  }

  @func()
  async daemonBootstrapContract(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.daemonBootstrapContractBody(source)
  }

  private async daemonBootstrapContractBody(source: Directory): Promise<string> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'shared-types', '--test', 'shared_types_integration', '--no-fail-fast', '--', 'daemon_bootstrap::', 'remote_connect::'])
      .stdout()
  }

  @func()
  async ownedWorkerTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.ownedWorkerTestsBody(source)
  }

  private async ownedWorkerTestsBody(source: Directory): Promise<string> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '-p', 'agents', '--all-targets', '--keep-going', ...CLIPPY_DENY_WARNINGS])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'agents', '--lib', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'agents', '--test', 'worker', '--test', 'leases', '--test', 'process', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'daemon-binding', '--test', 'worker_binding', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers-remote', '--test', 'providers_remote_integration', '--no-fail-fast', '--', 'lease_transport::', 'worker_transport::'])
      .stdout()
  }

  @func()
  async runtimeOwnershipTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.runtimeOwnershipTestsBody(source, runId)
  }

  private async runtimeOwnershipTestsBody(source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source)), runId)
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'shared-errors', '--test', 'shared_errors_integration', '--', 'worker::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers-remote', '--test', 'ssh_launcher', '--test', 'ssh_connect', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers-remote', '--test', 'providers_remote_integration', '--no-fail-fast', '--', 'ssh_staging::', 'transport::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', REMOTE_LIVE_PACKAGE, '--test', REMOTE_BOOTSTRAP_TEST, '--no-fail-fast', '--', '--test-threads=1'])
      .stdout()
  }

  @func()
  async historyIndexRangeBenchmark(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string, revisionLabel: string): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.historyIndexRangeBenchmarkBody(source, runId, revisionLabel)
  }

  private async historyIndexRangeBenchmarkBody(source: Directory, runId: string, revisionLabel: string): Promise<string> {
    if (runId.length === 0 || revisionLabel.length === 0) throw new Error('Benchmark run ID and revision label are required')
    return this.rustToolchainContainer(source, (await this.probedReleaseSizing(source)).cargoJobs)
      .withEnvVariable('HISTORY_BENCH_RUN_ID', runId)
      .withEnvVariable('HISTORY_BENCH_REVISION', revisionLabel)
      .withExec([...CARGO_SNAPSHOT, 'bench', '--locked', '-p', 'store', '--bench', 'commit_index_range'])
      .stdout()
  }

  @func()
  async historyIndexTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.historyIndexTestsBody(source)
  }

  private async historyIndexTestsBody(source: Directory): Promise<string> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'workspace-runtime', '--test', 'workspace_runtime_integration', '--', 'jobs::', 'graph_cache::', 'read_lane_isolation::'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'engine-git', '--test', 'engine_git_integration', '--no-fail-fast', '--', 'history_stream::', 'initial_commit_graph::'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'engine-git', '--lib', 'history_topology::tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'store', '--test', 'store_integration', '--', 'commit_index::'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'workspace-runtime', '--lib', 'history_index::tests'])
      .stdout()
  }

  @func()
  async ciToolTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.ciToolTestsBody(source, runId, await this.probedCargoJobs(source))
  }

  private async ciToolTestsBody(source: Directory, runId: string, cargoJobs: number, changedPaths?: File): Promise<string> {
    return this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, cargoJobs)), runId)
      .withFile(CHANGED_PATHS_FILE, changedPaths ?? emptyChangedPaths())
      .withExec(['python3', PARALLEL_UNITTEST, 'run', '--start', CI_TOOL_TESTS, '--jobs', String(CI_TOOL_TEST_WORKERS), '--changed-paths', CHANGED_PATHS_FILE])
      .stdout()
  }

  @func()
  async ciTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = 0, changedPaths?: File): Promise<string> {
    const jobs = cargoJobs === AUTO_SIZING ? sizeTestWorkers(await this.engineCapacity(source)) : cargoJobs
    let probe = dag.directory()
    for (const path of SOURCE_FILTER_PATHS) {
      probe = probe.withNewFile(path, 'intentionally invalid probe content\n')
    }
    return this.withLaneRunId(
      dag.container()
        .from(NODE_IMAGE)
        .withExec(['apt-get', 'update'])
        .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'git', 'make', 'python3'])
        .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: CI_TEST_SOURCE }))
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/original`, probe)
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/source`, dag.directory().withDirectory('/', probe, { exclude: SOURCE_IGNORE }))
        .withEnvVariable('NGG_SOURCE_FILTER_PROBE', SOURCE_FILTER_PROBE)
        .withWorkdir('/src'),
      runId,
    )
      .withExec(['node', '--experimental-strip-types', '--test', 'ci/tests/verify-lanes.test.mjs', 'ci/tests/resource-sizing.test.mjs', 'ci/tests/guest-image.test.mjs', 'ci/tests/lease-memory-sizing.test.mjs', 'ci/tests/nix-package.test.mjs', 'ci/tests/deb-version.test.mjs'])
      .withFile(CHANGED_PATHS_FILE, changedPaths ?? emptyChangedPaths())
      .withExec(['python3', PARALLEL_UNITTEST, 'run', '--start', CI_TESTS, '--jobs', String(jobs), '--fail-on-skip', '--changed-paths', CHANGED_PATHS_FILE])
      .withExec(['python3', 'tools/ci/license_inventory.py', '--check-notices', 'Cargo.lock', 'THIRD_PARTY_NOTICES.txt'])
      .withExec(['python3', '-c', discoveryProbe(DOC_TESTS, 'architecture docs')])
      .withExec(['python3', '-m', 'unittest', 'discover', '-s', DOC_TESTS])
      .withExec(['python3', '-c', "import unittest; loader = unittest.defaultTestLoader; patterns = ('test_drivers.py', 'test_run_gv.py', 'test_auto_scale_incus.py'); suite = unittest.TestSuite(loader.discover('tools/e2e/tests', pattern=pattern) for pattern in patterns); assert suite.countTestCases() >= 60, 'missing E2E driver tests'; result = unittest.TextTestRunner(verbosity=2).run(suite); raise SystemExit(not result.wasSuccessful() or bool(result.skipped))"])
      .stdout()
  }

  @func()
  async lintMacos(@argument({ ignore: SOURCE_IGNORE }) source: Directory, macosSdk: Directory, runId: string = ''): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.macosClippy(source, macosSdk, runId, await this.probedCargoJobs(source))
  }

  private async macosClippy(source: Directory, macosSdk: Directory, runId: string, cargoJobs: number, rustcTokens?: number): Promise<string> {
    const container = dag.container().from(RUST_IMAGE)
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'python3-venv', 'perl', 'make', 'pkg-config', 'cmake', 'file'])
      .withExec(['python3', '-m', 'venv', '/opt/zig'])
      .withExec(['/opt/zig/bin/pip', 'install', `ziglang==${CLI_ZIG_VERSION}`])
      .withFile(`${TOOLCHAIN_PATH}/${TOOLCHAIN_FILE}`, source.file(TOOLCHAIN_FILE))
      .withWorkdir(TOOLCHAIN_PATH)
      .withExec(['python3', '-c', `import subprocess, tomllib; config = tomllib.load(open('rust-toolchain.toml', 'rb'))['toolchain']; subprocess.run(['rustup', 'toolchain', 'install', config['channel'], '--profile', config['profile'], '--component', 'clippy', '--target', '${CLI_MACOS_TARGET}'], check=True)`])
      .withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)
      .withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))
      .withExec(['cargo', 'install', '--locked', '--version', CLI_ZIGBUILD_VERSION, 'cargo-zigbuild'])
      .withEnvVariable('CARGO_ZIGBUILD_PYTHON_PATH', '/opt/zig/bin/python')
      .withExec(['sh', '-ec', `printf '%s\n' '#!/bin/sh' 'exec cargo-zigbuild zig cc -- -g -fno-sanitize=all -target ${CLI_MACOS_ZIG_TARGET} "$@"' > ${CLI_MACOS_ZIG_CC} && chmod +x ${CLI_MACOS_ZIG_CC}`])
      .withEnvVariable(`CC_${CLI_MACOS_TARGET.replaceAll('-', '_')}`, CLI_MACOS_ZIG_CC)
      .withEnvVariable(`CARGO_TARGET_${CLI_MACOS_TARGET.replaceAll('-', '_').toUpperCase()}_LINKER`, CLI_MACOS_ZIG_CC)
      .withEnvVariable('SDKROOT', '/opt/macos-sdk')
      .withEnvVariable('MACOSX_DEPLOYMENT_TARGET', MACOS_DEPLOYMENT_TARGET)
      .withEnvVariable('OPENSSL_STATIC', '1')
      .withEnvVariable('LIBZ_SYS_STATIC', '1')
      .withMountedDirectory('/opt/macos-sdk', macosSdk)
      .withExec(['sh', '-ec', 'test -f "$SDKROOT/usr/include/stdio.h" && test -f "$SDKROOT/usr/lib/libSystem.tbd"'])
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(CARGO_CACHE_LOCK_LINKS)
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)
      .withMountedCache(CARGO_GIT_PATH, dag.cacheVolume(CARGO_GIT_VOLUME))
      .withWorkdir('/src')
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: RUST_SOURCE }))
    return this.withRustcTokens(this.withLaneRunId(this.withCargoTargetCache(container, CARGO_MACOS_BUILD_VOLUME_PREFIX), runId), rustcTokens)
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '--workspace', '--all-targets', '--keep-going', '--target', CLI_MACOS_TARGET, ...CLIPPY_DENY_WARNINGS])
      .stdout()
  }

  @func()
  async verify(@argument({ ignore: SOURCE_IGNORE }) source: Directory, tests: boolean = true, runId: string = '', cargoJobs: number = 0, laneConcurrency: number = 0, reportAll: boolean = false, macosSdk?: Directory, laneTargets: string = '', verifyMinutes: number = DEFAULT_VERIFY_MINUTES, changedPaths?: File, lanes: string = '', buildCommit: string = '', outsideMinutes: number = 0, nixCache: string = ''): Promise<string> {
    const outside = outsideMinutes !== 0
    if (outside && tests) throw new Error('outside checks run with --tests=false')
    const timeoutMs = outside ? outsideTimeoutMs(outsideMinutes) : verifyTimeoutMs(verifyMinutes)
    const laneGates = this.laneGates(tests, laneTargets)
    const gate = async (): Promise<string> => {
      await this.fetchCargoRegistry(source)
      return this.verifyBody(source, tests, runId, cargoJobs, laneConcurrency, reportAll, macosSdk, laneGates, timeoutMs, changedPaths, lanes, buildCommit, outside, nixCache)
    }
    return tests || outside ? gate() : this.withinFastBudget(gate())
  }

  private laneGates(tests: boolean, laneTargets: string): LaneGate[] {
    const entries = laneTargets.split(/\s+/).filter(entry => entry.length > 0)
    if (entries.length === 0) return []
    if (tests) throw new Error('lane gate runs with --tests=false')
    const gates = entries.map(entry => {
      const [packageName, targets = ''] = entry.split(':')
      const testTargets = targets.split(',').filter(target => target.length > 0)
      if (testTargets.length === 0) throw new Error('lane gate needs test targets')
      if (!PACKAGE_NAME_PATTERN.test(packageName)) throw new Error('lane target package must be a package name')
      for (const target of testTargets) {
        if (!LANE_TEST_TARGET_PATTERN.test(target)) throw new Error(`lane target is not a test target: ${target}`)
        if (ROOT_ONLY_TESTS.some(test => test.package === packageName && test.target === target)) throw new Error(`lane target needs the root-only runner: ${target}`)
      }
      if (packageName === NIX_LANE_PACKAGE
        && (NIX_LANE_TEST_TARGETS.some(target => !testTargets.includes(target))
          || testTargets.some(target => !NIX_LANE_TEST_TARGETS.includes(target) && target !== NIX_LANE_LIB_TARGET))) {
        throw new Error(`${NIX_LANE_PACKAGE} lane target must be ${NIX_LANE_PACKAGE}:${NIX_LANE_TEST_TARGETS.join(',')}`)
      }
      if (packageName === LORE_LANE_PACKAGE && testTargets.some(target => !LORE_LANE_TEST_TARGETS.includes(target))) {
        throw new Error(`${LORE_LANE_PACKAGE} lane target must be ${LORE_LANE_PACKAGE}:${LORE_LANE_TEST_TARGETS.join(',')}`)
      }
      return { packageName, testTargets }
    })
    if (new Set(gates.map(gate => gate.packageName)).size !== gates.length) throw new Error('lane gate names a package twice')
    return gates
  }

  private async withinFastBudget(gate: Promise<string>): Promise<string> {
    let timer: ReturnType<typeof setTimeout> | undefined
    const expired = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new FastGateBudgetExceeded()), FAST_GATE_BUDGET_MS)
    })
    try {
      return await Promise.race([gate, expired])
    } finally {
      clearTimeout(timer)
    }
  }

  private laneGateBuild(base: Container, gates: LaneGate[]): Container {
    const validated = base.withExec([...LANE_TARGETS, ...gates.map(gate => `${gate.packageName}:${gate.testTargets.join(',')}`)])
    return this.rustTestContainer(validated)
      .withEnvVariable(PACKAGE_TEST_COPY_ROOT_VARIABLE, PACKAGE_TEST_COPY_ROOT)
      .withExec(['python3', PACKAGE_TEST_RUNNER, PACKAGE_TEST_BUILD, ...gates.map(gate => gate.packageName)])
      .withExec(['test', '-x', `target/debug/${STRUCTURAL_HELPER}`])
  }

  private laneGateRun(built: Container, gates: LaneGate[], testJobs: number, timeoutMs: number): Promise<string> {
    const concurrentGates = Math.min(gates.length, testJobs, MAX_CONCURRENT_TEST_SHARDS)
    const detached = built.withoutMount(CARGO_TARGET_PATH)
      .withoutEnvVariable('RUSTC_WRAPPER')
      .withDirectory(CARGO_TARGET_PATH, built.directory(PACKAGE_TEST_COPY_ROOT), { owner: RUST_TEST_USER })
      .withExec(['install', '-d', '-o', RUST_TEST_USER, CARGO_TARGET_PATH, CARGO_TARGET_TMP_PATH])
    const largestFirst = [...gates].sort((left, right) => right.testTargets.length - left.testTargets.length)
    return verifyLanes(largestFirst.map(gate => ({ name: gate.packageName, run: () => detached.withEnvVariable('RUST_TEST_THREADS', String(sizePackageTestThreads(testJobs, concurrentGates, gate.packageName))).withExec(['python3', PACKAGE_TEST_RUNNER, gate.packageName, ...gate.testTargets, ...laneRootSkips(gate.packageName)]).stdout() })), { maxConcurrent: concurrentGates, reportAll: true, timeoutMs })
  }

  private async verifyBody(source: Directory, tests: boolean = true, runId: string = '', cargoJobs: number = 0, laneConcurrency: number = 0, reportAll: boolean = false, macosSdk?: Directory, laneGates: LaneGate[] = [], timeoutMs: number = VERIFY_TIMEOUT_MS, changedPaths?: File, lanes: string = '', buildCommit: string = '', outside: boolean = false, nixCache: string = ''): Promise<string> {
    const capacity = await this.engineCapacity(source, runId)
    const cargoLaneGates = laneGates.filter(gate => gate.packageName !== NIX_LANE_PACKAGE && gate.packageName !== LORE_LANE_PACKAGE)
    const nixLaneTouched = tests || laneGates.some(gate => gate.packageName === NIX_LANE_PACKAGE)
    const nixLaneRequested = nixLaneTouched && nixCache !== ''
    const baseLaneNames = selectLanes(tests || outside ? VERIFY_LANE_NAMES : FAST_VERIFY_LANE_NAMES, lanes)
    const laneNames: ReadonlyArray<(typeof VERIFY_LANE_NAMES)[number] | typeof MACOS_CLIPPY_LANE> = macosSdk === undefined
      ? baseLaneNames
      : [...baseLaneNames, MACOS_CLIPPY_LANE]
    const skippedMacosClippy = macosSdk === undefined ? '\n\n[macosClippy] SKIPPED\nno macOS SDK' : ''
    const skippedNixLane = nixLaneTouched && !nixLaneRequested ? `\n\n[${NIX_LANE_PACKAGE}] SKIPPED\n${NIX_LANE_SKIP_REASON}` : ''
    const skipped = `${skippedMacosClippy}${skippedNixLane}`
    const concurrentRustProcesses = new Map([[RUST_LANE, Number(tests || cargoLaneGates.length > 0)]])
    const sizedLaneNames = laneNames.filter(name => !ADMISSION_LANE_NAMES.has(name))
    const sizing = sizeGate(capacity, cargoJobs, laneConcurrency, sizedLaneNames, CARGO_LANE_NAMES, concurrentRustProcesses)
    const withoutRustLane = !laneNames.includes(RUST_LANE)
    const sharesCompiler = tests ? withoutRustLane || laneNames.every(name => name === RUST_LANE || !CARGO_LANE_NAMES.has(name)) : cargoLaneGates.length > 0
    const sideBySideTokens = sharesCompiler && !outside && (tests || macosSdk !== undefined) ? sizeRustcTokens(capacity, sizing, SIDE_BY_SIDE_CARGO_PROCESSES) : undefined
    const rustcTokens = sideBySideTokens ?? (sharesCompiler ? sizeRustcTokens(capacity, sizing) : undefined)
    const sharesTokens = rustcTokens !== undefined
    const runCargo = limitConcurrency(sizing.cargoConcurrency)
    const runLint = sharesTokens ? limitConcurrency(sideBySideTokens === undefined ? 1 : SIDE_BY_SIDE_LINTS) : runCargo
    const runPackageTests = sharesTokens ? limitConcurrency(1) : runCargo
    const shardConcurrency = sharesTokens ? SHARED_GATE_TEST_SHARDS : sizing.cargoConcurrency
    const runShards = sharesTokens ? limitConcurrency(shardConcurrency) : runCargo
    const sizingReport = `ci_gate_sizing cpu_count=${capacity.cpu_count} memory_bytes=${capacity.memory_bytes} lease_slots=${capacity.lease_slots} cargo_jobs=${sizing.cargoJobs} lane_concurrency=${sizing.laneConcurrency} cargo_concurrency=${sizing.cargoConcurrency} shared_rustc_tokens=${rustcTokens ?? 0}`
    const gateRust = (volume: string): Container => this.withRustcTokens(this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs, volume)), runId), rustcTokens)
    const yieldingGateRust = (volume: string): Container => gateRust(volume).with(yieldingRustc)
    const lint = (tests ? yieldingGateRust : gateRust)(CARGO_CLIPPY_VOLUME)
      .withExec(['python3', RESOURCE_OBSERVATION_PATH, '--cargo-jobs', String(sizing.cargoJobs), '--lane-concurrency', String(sizing.laneConcurrency)])
    const formatted = lint.withExec(['cargo', 'fmt', '--all', '--', '--check'])
    const rust = gateRust(CARGO_SHARDED_TEST_VOLUME)
      .with(withBuildCommit(buildCommit))
    const prepared = this.rustTestContainer(rust
      .withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'workspace', JSON.stringify(ROOT_ONLY_TESTS)])
      .withExec(['python3', SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST]))
      .withExec([...LANE_POPULATION, 'consolidated', RUST_TEST_MANIFEST])
    const clippy = (): Promise<string> => (outside ? clippyPackages(lint, laneGates.map(gate => gate.packageName)) : clippyProduction(lint.withExec(CLIPPY_ALL_TARGETS))).stdout()
    const clippyLane = (): Promise<string> => runLint(clippy)
    const workspaceRust = (): Promise<string> => prepared.withExec([...CARGO_SNAPSHOT, 'test', '--locked', '--workspace', '--doc', '--no-fail-fast', '--', ...ROOT_ONLY_SKIP_ARGS])
      .withDirectory('/src/tools/e2e/tests', source.directory('tools/e2e/tests'))
      .withExec(['install', '-D', `${CARGO_TARGET_PATH}/debug/${CLI_BINARY}`, `/e2e-output/${CLI_BINARY}`])
      .withExec(['install', '-D', `${CARGO_TARGET_PATH}/debug/${DAEMON_PACKAGE}`, '/e2e-output/gitvane-daemon'])
      .withEnvVariable('GITVANE_GV_BIN', `/e2e-output/${CLI_BINARY}`)
      .withEnvVariable('GITVANE_DAEMON_BIN', '/e2e-output/gitvane-daemon')
      .withExec(['python3', '-c', "import unittest; suite = unittest.defaultTestLoader.discover('tools/e2e/tests', pattern='test_gv_*_differential.py'); assert suite.countTestCases() >= 2, 'missing gv differential tests'; result = unittest.TextTestRunner(verbosity=2).run(suite); raise SystemExit(not result.wasSuccessful() or bool(result.skipped))"])
      .stdout()
    const loreTasks = tests || laneGates.some(gate => gate.packageName === LORE_LANE_PACKAGE)
      ? [{ name: LORE_LANE_PACKAGE, run: () => runPackageTests(() => this.loreHelperBody(source, runId, sizing.cargoJobs, rustcTokens)) }]
      : []
    const nixTasks = nixLaneRequested
      ? [{ name: NIX_LANE_PACKAGE, run: () => nixPackage(source, NIX_LANE_PACKAGE, NIX_CACHE_ARCHITECTURE, nixCache) }]
      : []
    const clippyWithPackageTests = async (): Promise<string> => {
      if (cargoLaneGates.length + loreTasks.length + nixTasks.length === 0) return clippyLane()
      const tasks = [{ name: 'clippy', run: clippyLane }]
      if (cargoLaneGates.length > 0) {
        const build = this.laneGateBuild(gateRust(CARGO_SHARDED_TEST_VOLUME), cargoLaneGates)
        tasks.push({ name: 'packageTests', run: () => runPackageTests(async () => {
          const built = await build.sync()
          return this.laneGateRun(built, cargoLaneGates, sizePackageTestJobs(capacity), timeoutMs)
        }) })
      }
      tasks.push(...loreTasks, ...nixTasks)
      return verifyLanes(tasks, { maxConcurrent: tasks.length, reportAll: true, timeoutMs })
    }
    const guestPinsTest = (container: Container, pins: string, name: string, profile: string[] = []): Promise<string> => container
      .withEnvVariable(DEV_GUEST_IMAGE_PINS_VARIABLE, `/src/crates/workspace-runtime/tests/fixtures/${pins}`)
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', ...profile, '-p', 'workspace-runtime', '--test', 'workspace_runtime_integration', '--', `guest_layers::${name}`, '--exact', '--ignored'])
      .stdout()
    const guestPinsRelease = (): Promise<string> => guestPinsTest(yieldingGateRust(CARGO_TARGET_VOLUME)
      .withEnvVariable(GUEST_PINS_RELEASE_LTO_VARIABLE, GUEST_PINS_RELEASE_LTO)
      .withEnvVariable(GUEST_PINS_RELEASE_OPT_LEVEL_VARIABLE, GUEST_PINS_RELEASE_OPT_LEVEL)
      .withEnvVariable(GUEST_PINS_RELEASE_CODEGEN_UNITS_VARIABLE, GUEST_PINS_RELEASE_CODEGEN_UNITS), 'missing-dev-pins.txt', 'release_build_ignores_invalid_dev_override', ['--release'])
    const guestPinsBoth = (): Promise<string> => verifyLanes(timedTasks([
      { name: 'guestPins', run: () => guestPinsTest(yieldingGateRust(CARGO_GUEST_PINS_VOLUME), 'dev_guest_image_pins.txt', 'debug_override_embeds_and_fetches_dev_pins') },
      { name: 'guestPinsRelease', run: guestPinsRelease },
    ]), { maxConcurrent: sharesTokens && sideBySideTokens === undefined ? GUEST_PINS_CONCURRENT_BUILDS : 1, reportAll: true, timeoutMs })
    const runRust = async (): Promise<string> => {
      if (!tests) return clippyWithPackageTests()
      const cargoRealRunId = runId.length === 0 ? 'full-verify' : `full-verify-${runId}`
      const volumeLanes = [
        { name: 'clippy', run: clippy },
        { name: 'guestPinsBoth', run: guestPinsBoth },
        { name: 'workspace', run: workspaceRust },
        { name: 'acceptance', run: () => rust.withEnvVariable('CARGO_BUILD_JOBS', CARGO_REAL_ACCEPTANCE_JOBS).withEnvVariable('NGG_CARGO_REAL_ACCEPTANCE', '1').withEnvVariable('NGG_CARGO_REAL_RUN_ID', cargoRealRunId).withExec(['python3', CARGO_REAL_ACCEPTANCE]).stdout() },
      ]
      const besideLanes = sideBySideTokens === undefined ? [] : volumeLanes.filter(({ name }) => name !== 'clippy')
      const ownVolumeLanes = besideLanes.filter(({ name }) => name === 'guestPinsBoth')
      const inTurn = (lanes: typeof volumeLanes) => () => verifyLanes(timedTasks(lanes.map(({ name, run }) => ({ name, run: () => runLint(run) }))), { maxConcurrent: 1, reportAll: true, timeoutMs })
      const rustTasks = [
        { name: 'shards', run: () => this.runPreparedTestShards(prepared, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, sizing.cargoJobs, timeoutMs, runShards, shardConcurrency) },
        { name: 'volume', run: inTurn(volumeLanes.filter(lane => !besideLanes.includes(lane))) },
        ...(besideLanes.length > 0 ? [{ name: 'besideVolume', run: inTurn(besideLanes.filter(lane => !ownVolumeLanes.includes(lane))) }] : []),
        ...ownVolumeLanes.map(lane => ({ name: lane.name, run: () => verifyLanes(timedTasks([lane]), { maxConcurrent: 1, reportAll: true, timeoutMs }) })),
            ...loreTasks,
        ...nixTasks,
      ]
      return verifyLanes(rustTasks, { maxConcurrent: rustTasks.length, reportAll: true, timeoutMs })
    }

    const rustSubLanes = [
      { name: 'fmt', run: () => formatted.stdout() },
      { name: 'ciToolTests', run: () => this.ciToolTestsBody(source, runId, sizing.cargoJobs, changedPaths) },
      { name: 'cargo', run: runRust },
    ].filter(lane => !outside || (lane.name === 'cargo') === (laneGates.length > 0))

    const laneRunners: Record<(typeof VERIFY_LANE_NAMES)[number], () => Promise<string>> = {
      rust: () => verifyLanes(rustSubLanes, { maxConcurrent: rustSubLanes.length, reportAll: true, timeoutMs }),
      muslClippy: () => this.muslClippyBody(source, runId, sizing.cargoJobs, rustcTokens),
      muslDaemonTests: () => this.muslDaemonTestsBody(source, runId, sizing.cargoJobs, rustcTokens),
      gitCredentialAttributes: () => this.gitCredentialAttributesBody(source, runId, sizing.cargoJobs, rustcTokens),
      ciTests: () => this.ciTests(source, runId, sizing.cargoJobs, changedPaths),
      licenseAudit: () => this.licenseAuditBody(source, runId, sizing.cargoJobs),
    }
    const macosClippyRunner = macosSdk === undefined
      ? undefined
      : () => this.macosClippy(source, macosSdk, runId, sizing.cargoJobs, rustcTokens)
    const timedTasks = (tasks: Array<{ name: string; run: () => Promise<string> }>) => tasks.map(({ name, run }) => ({ name, run: async () => {
      const started = Date.now()
      try {
        const output = await run()
        return `${laneTiming(name, started)}\n${output}`
      } catch (error) {
        const timing = laneTiming(name, started)
        if (error instanceof Error) {
          error.message = `${timing}\n${error.message}`
          throw error
        }
        throw new Error(`${timing}\n${String(error)}`, { cause: error })
      }
    } }))
    const launchOrder = sharesTokens ? [...laneNames].sort((left, right) => Number(right === MACOS_CLIPPY_LANE) - Number(left === MACOS_CLIPPY_LANE)) : laneNames
    const maxLanes = sharesTokens && laneConcurrency === AUTO_SIZING ? laneNames.length : sizing.laneConcurrency
    const laneTasks = launchOrder.map(name => ({ name, run: () => {
      const runner = name === MACOS_CLIPPY_LANE ? macosClippyRunner : laneRunners[name]
      if (runner === undefined) throw new Error('macOS Clippy requires a macOS SDK')
      return name !== RUST_LANE && CARGO_LANE_NAMES.has(name) ? runLint(runner) : runner()
    } }))

    try {
      const output = await verifyLanes(timedTasks(laneTasks), { maxConcurrent: maxLanes, reportAll: reportAll || sharesTokens, timeoutMs, unboundedNames: LIGHT_LANE_NAMES, fatalNames: ADMISSION_LANE_NAMES })
      return `${sizingReport}\n${output}${skipped}`
    } catch (error) {
      if (error instanceof Error) {
        error.message = `${sizingReport}\n${error.message}${skipped}`
        throw error
      }
      throw new Error(`${sizingReport}${skipped}`, { cause: error })
    }
  }

  @func()
  async licenseAudit(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = 0): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.licenseAuditBody(source, runId, cargoJobs)
  }

  @func()
  async licenseNotices(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = 0): Promise<File> {
    await this.fetchCargoRegistry(source)
    return (await this.licenseNoticesContainer(source, runId, cargoJobs, ['--write'])).file('/src/THIRD_PARTY_NOTICES.txt')
  }

  private async licenseAuditBody(source: Directory, runId: string = '', cargoJobs: number = 0): Promise<string> {
    const licenses = await (await this.licenseNoticesContainer(source, runId, cargoJobs, [])).stdout()
    return `${licenses}${await this.advisoryAudit(source, runId, cargoJobs)}`
  }

  private async advisoryAudit(source: Directory, runId: string, cargoJobs: number): Promise<string> {
    const rust = this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs)), runId)
      .withMountedCache(CARGO_DENY_HOME_PATH, dag.cacheVolume(CARGO_DENY_HOME_VOLUME), { sharing: CacheSharingMode.Locked })
      .withEnvVariable(ADVISORY_FETCH_STAMP, new Date().toISOString())
      .withExec(['sh', '-ec', ADVISORY_FETCH])
      .withExec([CARGO_DENY_BINARY, '--locked', '--all-features', 'check', '--disable-fetch', 'advisories'])
      .withExec(['sh', '-ec', `cp -a "$CARGO_HOME/advisory-dbs" ${ADVISORY_DATABASES}`])
    return this.withLaneRunId(dag.container().from(PYTHON_IMAGE), runId)
      .withWorkdir('/src')
      .withFile('/src/deny.toml', source.file('deny.toml'))
      .withFile('/src/vendor/PINS.toml', source.file('vendor/PINS.toml'))
      .withFile('/src/tools/ci/advisories.py', source.file('tools/ci/advisories.py'))
      .withDirectory(ADVISORY_DATABASES, rust.directory(ADVISORY_DATABASES))
      .withExec(['python3', 'tools/ci/advisories.py', 'deny.toml', 'vendor/PINS.toml', ADVISORY_DATABASES])
      .stdout()
  }

  private async installCargoDeny(): Promise<void> {
    await dag.container().from(RUST_IMAGE)
      .withMountedCache(CARGO_DENY_HOME_PATH, dag.cacheVolume(CARGO_DENY_HOME_VOLUME), { sharing: CacheSharingMode.Locked })
      .withEnvVariable('CARGO_HOME', CARGO_DENY_HOME_PATH)
      .withExec(['cargo', 'install', '--locked', '--jobs', CARGO_DENY_INSTALL_JOBS, '--version', CARGO_DENY_VERSION, 'cargo-deny'])
      .sync()
  }

  @func()
  async loreHelper(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = 0): Promise<string> {
    return this.loreHelperBody(source, runId, await this.probedCargoJobs(source, cargoJobs))
  }

  private async loreHelperBody(source: Directory, runId: string, cargoJobs: number, rustcTokens?: number): Promise<string> {
    await this.installCargoDeny()
    const rust = this.withLaneRunId(this.rustToolchainContainer(source, cargoJobs, LORE_HELPER_VOLUME), runId)
    return this.withLoreHelper(this.withRustcTokens(rust, rustcTokens))
      .withMountedCache(CARGO_DENY_HOME_PATH, dag.cacheVolume(CARGO_DENY_HOME_VOLUME), { sharing: CacheSharingMode.Locked })
      .withExec(['sh', '-ec', `${LORE_HELPER_STEPS}
cargo fmt --check -- --config-path /src/rustfmt.toml
${CARGO_DENY_BINARY} --locked --all-features check --config /src/deny.toml licenses bans; passed licences
cargo clippy --locked --all-targets -- -D warnings; passed clippy
cargo test --locked -- --nocapture; passed tests`])
      .stdout()
  }

  @func()
  async loreServerProof(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    const server = dag.container({ platform: ENGINE_PLATFORM_AMD64 }).from(LORE_SERVER_IMAGE).rootfs()
    const rust = this.rustToolchainContainer(source, await this.probedCargoJobs(source), LORE_HELPER_VOLUME, ENGINE_PLATFORM_AMD64)
    return this.withLoreHelper(this.withLaneRunId(rust, runId))
      .withDirectory(`${LORE_SERVER_KIT}/image`, server, { include: LORE_SERVER_FILES })
      .withMountedTemp(`${LORE_SERVER_KIT}/full`, { size: LORE_SERVER_SMALL_DISK_BYTES })
      .withEnvVariable('GITVANE_LORE_SERVER_KIT', LORE_SERVER_KIT)
      .withExec(['sh', '-ec', `${LORE_HELPER_STEPS}
cargo test --locked --no-run; passed build
python3 ${LORE_SERVER_KIT_TOOL} ${LORE_SERVER_KIT} > ${LORE_SERVER_KIT}/issuer.log 2>&1 &
for _ in $(seq 60); do test -e ${LORE_SERVER_KIT}/ready && break; sleep 1; done
test -e ${LORE_SERVER_KIT}/ready || { cat ${LORE_SERVER_KIT}/issuer.log >&2; exit 1; }
timeout ${LORE_SERVER_PROOF_SECONDS} cargo test --locked --test repository -- --ignored --nocapture --test-threads=4 server:: 2>&1; passed server-proof
cargo clippy --locked --test repository -- -D warnings; passed clippy`])
      .stdout()
  }

  @func()
  async loreHelperBinary(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, macosSdk?: Directory): Promise<Directory> {
    return this.loreHelperReleased(source, target, macosSdk)
  }

  @func()
  async gpuiLoreHelper(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, sourceRevision: string, macosSdk?: Directory): Promise<Directory> {
    return this.gpuiLoreHelperBody(source, target, sourceRevision, macosSdk)
  }

  private async gpuiLoreHelperBody(source: Directory, target: string, sourceRevision: string, macosSdk?: Directory): Promise<Directory> {
    this.requireSourceRevision(sourceRevision)
    return (await this.loreHelperReleased(source, target, macosSdk)).withNewFile(MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
  }

  private async loreHelperReleased(source: Directory, target: string, macosSdk?: Directory): Promise<Directory> {
    const { cargoJobs } = await this.probedReleaseSizing(source, LORE_HELPER_RELEASE_JOBS)
    const volume = `${LORE_HELPER_VOLUME}-${target}`
    const platform = LORE_HELPER_LINUX_PLATFORMS[target]
    if (platform === undefined && (target !== LORE_HELPER_MACOS_TARGET || macosSdk === undefined)) throw new Error(LORE_HELPER_TARGET_UNSUPPORTED)
    const container = macosSdk === undefined
      ? this.rustToolchainContainer(source, cargoJobs, volume, platform as Platform)
      : this.withCargoTargetCache(this.macosReleaseContainer(source, macosSdk, cargoJobs), volume)
    const released = this.withLoreHelper(container)
      .withFile('/lore_helper_notices.py', source.file(LORE_HELPER_NOTICES_TOOL))
      .withExec(['sh', '-ec', `${LORE_HELPER_STEPS}
cargo ${macosSdk === undefined ? 'build' : 'zigbuild'} --release --locked --bin ${LORE_HELPER_BINARY} --target ${target}; passed release
install -D ${CARGO_TARGET_PATH}/${target}/release/${LORE_HELPER_BINARY} /lore-output/${LORE_HELPER_BINARY}
cargo metadata --locked --offline --format-version 1 --filter-platform ${target} > /lore-metadata.json
python3 /lore_helper_notices.py ${LORE_HELPER_LICENCES} /lore-output/${LORE_HELPER_NOTICES} < /lore-metadata.json
stat -c 'lore_helper size_bytes=%s' /lore-output/${LORE_HELPER_BINARY}`])
      .directory('/lore-output')
    await timedStep(LORE_HELPER_STEP, () => released.sync())
    return released
  }

  private withLoreHelper(container: Container): Container {
    return container
      .withEnvVariable('CARGO_TARGET_DIR', CARGO_TARGET_PATH)
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_ONLINE_VALUE)
  }

  private async licenseNoticesContainer(source: Directory, runId: string, cargoJobs: number, inventoryFlags: string[]): Promise<Container> {
    await this.installCargoDeny()
    const rust = this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs)), runId)
      .withMountedCache(CARGO_DENY_HOME_PATH, dag.cacheVolume(CARGO_DENY_HOME_VOLUME), { sharing: CacheSharingMode.Locked })
      .withExec([CARGO_DENY_BINARY, '--locked', '--all-features', 'check', 'licenses', 'bans'])
      .withExec(['sh', '-ec', `if ${CARGO_DENY_HOME_PATH}/bin/cargo-deny --manifest-path /src/ci/tests/fixtures/gpl3/Cargo.toml check --config /src/deny.toml licenses > /tmp/gpl3-deny.log 2>&1; then echo 'GPL-3.0-only fixture was accepted' >&2; exit 1; fi; grep -q GPL-3.0-only /tmp/gpl3-deny.log || { cat /tmp/gpl3-deny.log >&2; exit 1; }`])
      .withExec(['sh', '-ec', 'cargo metadata --locked --format-version=1 --all-features > /tmp/cargo-license-metadata.json'])
    return this.withLaneRunId(dag.container().from(PYTHON_IMAGE), runId)
      .withWorkdir('/src')
      .withFile('/src/Cargo.lock', source.file('Cargo.lock'))
      .withFile('/src/THIRD_PARTY_NOTICES.txt', source.file('THIRD_PARTY_NOTICES.txt'))
      .withFile('/src/tools/ci/license_inventory.py', source.file('tools/ci/license_inventory.py'))
      .withFile(`/src/${VENDOR_PINS_SCRIPT}`, source.file(VENDOR_PINS_SCRIPT))
      // withDirectory hard links every file to the engine's source layer.
      // cp -a drops those links and keeps links inside vendor/.
      .withDirectory(VENDOR_PINS_STAGED, source.directory('vendor'), { include: VENDOR_PINS_SOURCE })
      .withExec(['cp', '-a', VENDOR_PINS_STAGED, '/src/vendor'])
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(['python3', VENDOR_PINS_SCRIPT, '--fetch', VENDOR_PINS_ARCHIVES])
      .withFile('/tmp/cargo-license-metadata.json', rust.file('/tmp/cargo-license-metadata.json'))
      .withExec(['python3', 'tools/ci/license_inventory.py', 'Cargo.lock', '/tmp/cargo-license-metadata.json', 'THIRD_PARTY_NOTICES.txt', ...inventoryFlags])
  }

  @func()
  async cliBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, macosSdk: Directory, buildCommit: string = '', accountRelayUrl: string = ''): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.cliBuildBody(source, macosSdk, buildCommit, accountRelayUrl)
  }

  private async cliBuildBody(source: Directory, macosSdk: Directory, buildCommit: string, accountRelayUrl: string): Promise<Directory> {
    const cargoJobs = await this.probedCargoJobs(source)
    const builder = dag.container().from(RUST_IMAGE)
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'python3-venv', 'perl', 'make', 'pkg-config', 'cmake', 'file'])
      .withExec(['python3', '-m', 'venv', '/opt/zig'])
      .withExec(['/opt/zig/bin/pip', 'install', `ziglang==${CLI_ZIG_VERSION}`])
      .withFile(`${TOOLCHAIN_PATH}/${TOOLCHAIN_FILE}`, source.file(TOOLCHAIN_FILE))
      .withWorkdir(TOOLCHAIN_PATH)
      .withExec(['python3', '-c', `import subprocess, tomllib; config = tomllib.load(open('rust-toolchain.toml', 'rb'))['toolchain']; subprocess.run(['rustup', 'toolchain', 'install', config['channel'], '--profile', config['profile'], '--target', '${CLI_MACOS_TARGET}'], check=True)`])
      .withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)
      .withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))
      .withExec(['cargo', 'install', '--locked', '--version', CLI_ZIGBUILD_VERSION, 'cargo-zigbuild'])
      .withEnvVariable('CARGO_ZIGBUILD_PYTHON_PATH', '/opt/zig/bin/python')
      .withEnvVariable('SDKROOT', '/opt/macos-sdk')
      .withEnvVariable('MACOSX_DEPLOYMENT_TARGET', MACOS_DEPLOYMENT_TARGET)
      .withEnvVariable('OPENSSL_STATIC', '1')
      .withEnvVariable('LIBZ_SYS_STATIC', '1')
      .withMountedDirectory('/opt/macos-sdk', macosSdk)
      .withExec(['sh', '-ec', 'test -f "$SDKROOT/usr/include/stdio.h" && test -f "$SDKROOT/usr/lib/libSystem.tbd"'])
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(CARGO_CACHE_LOCK_LINKS)
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)
      .withMountedCache(CARGO_GIT_PATH, dag.cacheVolume(CARGO_GIT_VOLUME))
      .withWorkdir('/src')
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: RUST_SOURCE }))
      .with(withBuildCommit(buildCommit))
      .with(withAccountRelayUrl(accountRelayUrl))
      .with(withProfileOverrides(CLI_PROFILE_OVERRIDES))
      .withExec(['cargo', 'zigbuild', '--locked', '-p', CLI_PACKAGE, '--bin', CLI_BINARY, '-p', 'engine-git', '--bin', STRUCTURAL_HELPER, '--features', CLI_MACOS_CROSS_FEATURE, '--target', CLI_MACOS_TARGET])
      .withExec(['sh', '-ec', `file target/${CLI_MACOS_TARGET}/debug/${CLI_BINARY} | grep -E 'Mach-O 64-bit (arm64|aarch64) executable'`])
      .withExec(['sh', '-ec', `file target/${CLI_MACOS_TARGET}/debug/${STRUCTURAL_HELPER} | grep -E 'Mach-O 64-bit (arm64|aarch64) executable'`])
      .withExec(['install', '-D', `target/${CLI_MACOS_TARGET}/debug/${CLI_BINARY}`, `/cli-output/${CLI_BINARY}`])
      .withExec(['install', '-D', `target/${CLI_MACOS_TARGET}/debug/${STRUCTURAL_HELPER}`, `/cli-output/${STRUCTURAL_HELPER}`])
      .withExec(['sh', '-ec', cliSchemaFromSource('/cli-output')])
    return builder.directory('/cli-output')
  }

  @func()
  async daemonMacosBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, macosSdk: Directory, devGuestPins?: File, buildCommit: string = ''): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.daemonMacosBuildBody(source, macosSdk, devGuestPins, buildCommit)
  }

  private async daemonMacosBuildBody(source: Directory, macosSdk: Directory, devGuestPins?: File, buildCommit: string = ''): Promise<Directory> {
    const release = devGuestPins === undefined
    const profile = release ? GPUI_PROFILE : DAEMON_DEV_PROFILE
    const output = release ? GPUI_PROFILE : DAEMON_DEV_OUTPUT
    const binary = `target/${DAEMON_MACOS_TARGET}/${output}/${DAEMON_BINARY}`
    const buildAndInstall = [
      `cargo zigbuild --locked --profile ${profile} -p ${DAEMON_PACKAGE} --bin ${DAEMON_BINARY} --target ${DAEMON_MACOS_TARGET}`,
      `file ${binary} | grep -E 'Mach-O 64-bit (arm64|aarch64) executable'`,
      `cargo build --locked --profile ${DAEMON_DEV_PROFILE} -p ${DAEMON_PACKAGE} --bin ${DAEMON_BINARY} --bin verify_daemon_bundle`,
      `install -D ${binary} ${DAEMON_MACOS_OUTPUT}/${DAEMON_BINARY}`,
      `python3 /src/tools/ci/daemon_bundle.py ${DAEMON_MACOS_OUTPUT} ${DAEMON_MACOS_TARGET} /src/Cargo.toml target/${DAEMON_DEV_OUTPUT}/verify_daemon_bundle target/${DAEMON_DEV_OUTPUT}/${DAEMON_BINARY}`,
    ].join('\n')
    const base = this.macosReleaseContainer(source, macosSdk, (await this.probedReleaseSizing(source)).cargoJobs)
    const builder = this.withCargoTargetCache(base, release ? MACOS_RELEASE_VOLUME : `${CARGO_MACOS_BUILD_VOLUME_PREFIX}-daemon-${profile}`)
      .with(withBuildCommit(buildCommit))
      .with(withDevGuestPins(devGuestPins))
      .withExec(['sh', '-ec', buildAndInstall])
    const bundle = builder.directory(DAEMON_MACOS_OUTPUT)
    await timedStep(`daemon-${DAEMON_MACOS_TARGET}`, () => bundle.sync())
    return bundle
  }

  @func()
  async cliBuildLinux(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, buildCommit: string = '', devGuestPins?: File, accountRelayUrl: string = ''): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.cliBuildLinuxBody(source, target, buildCommit, devGuestPins, accountRelayUrl)
  }

  private async cliBuildLinuxBody(source: Directory, target: string, buildCommit: string, devGuestPins: File | undefined, accountRelayUrl: string, release?: ReleaseSizing & { releaseTag: string }): Promise<Directory> {
    const architecture = CLI_LINUX_ARCHITECTURES[target]
    if (architecture === undefined) throw new Error(CLI_LINUX_TARGET_UNSUPPORTED)
    if (target === MUSL_TARGET_X86_64 || target === MUSL_TARGET_AARCH64) {
      const nativeTarget = await this.nativeMuslTarget()
      const cross = target !== nativeTarget
      const profile = release === undefined ? 'debug' : GPUI_PROFILE
      const cacheVolume = `${CARGO_CLI_BUILD_VOLUME_PREFIX}-${nativeTarget}-${target}${release === undefined ? '' : `-${profile}`}`
      const container = this.muslContainer(source, nativeTarget, cacheVolume, release?.cargoJobs ?? await this.probedCargoJobs(source), cross ? target : undefined)
      const build = [...CARGO_SNAPSHOT, cross ? 'zigbuild' : 'build', '--locked', '-p', CLI_PACKAGE, '-p', 'engine-git', '--target', target, ...(release === undefined ? [] : [`--${profile}`]), ...(cross ? ['--features', CLI_MUSL_CROSS_FEATURE] : [])]
      const builder = container
        .with(withBuildCommit(buildCommit))
        .with(withAccountRelayUrl(accountRelayUrl))
        .with(release === undefined ? withProfileOverrides(devGuestPins === undefined ? CLI_PROFILE_OVERRIDES : DEV_STRIPPED_OVERRIDES) : withReleaseTag(release.releaseTag))
        .with(withDevGuestPins(devGuestPins))
        .with((libraries) => release === undefined ? libraries : libraries.withExec([...build, '--lib']))
        .withExec([...build, '--bins', ...(release === undefined ? [] : ['--jobs', `${release.linkJobs}`])])
        .withExec(['sh', '-ec', `file target/${target}/${profile}/${CLI_BINARY} | grep -E 'ELF 64-bit LSB [^,]*executable, ${architecture}.*${CLI_MUSL_STATIC_LINK}'`])
        .withExec(['sh', '-ec', `file target/${target}/${profile}/${STRUCTURAL_HELPER} | grep -E 'ELF 64-bit LSB [^,]*executable, ${architecture}.*${CLI_MUSL_STATIC_LINK}'`])
        .withExec(['install', '-D', `target/${target}/${profile}/${CLI_BINARY}`, `/cli-output/${CLI_BINARY}`])
        .withExec(['install', '-D', `target/${target}/${profile}/${STRUCTURAL_HELPER}`, `/cli-output/${STRUCTURAL_HELPER}`])
      const runtime = dag.container({ platform: this.muslPlatform(target) })
        .from(MUSL_RUNTIME_IMAGE)
        .withFile(`/bundle/${CLI_BINARY}`, builder.file(`/cli-output/${CLI_BINARY}`))
        .withExec(['sh', '-ec', `/bundle/${CLI_BINARY} --version | sed -En '${CLI_SCHEMA_SED}' > /bundle/${CLI_SCHEMA_FILE} && test -s /bundle/${CLI_SCHEMA_FILE}`])
      await runtime.stdout()
      return builder.directory('/cli-output').withFile(CLI_SCHEMA_FILE, runtime.file(`/bundle/${CLI_SCHEMA_FILE}`))
    }
    const builder = this.rustToolchainContainer(source, await this.probedCargoJobs(source), `${CARGO_CLI_BUILD_VOLUME_PREFIX}-${target}`)
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'file'])
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${target}' || { echo 'Requested gv target must match the engine native Rust host' >&2; exit 1; }`])
      .with(withBuildCommit(buildCommit))
      .with(withAccountRelayUrl(accountRelayUrl))
      .with(withProfileOverrides(devGuestPins === undefined ? CLI_PROFILE_OVERRIDES : DEV_STRIPPED_OVERRIDES))
      .with(withDevGuestPins(devGuestPins))
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', CLI_PACKAGE, '--bin', CLI_BINARY, '-p', 'engine-git', '--bin', STRUCTURAL_HELPER, '--target', target])
      .withExec(['sh', '-ec', `file target/${target}/debug/${CLI_BINARY} | grep -E 'ELF 64-bit LSB [^,]*executable, ${architecture}'`])
      .withExec(['sh', '-ec', `file target/${target}/debug/${STRUCTURAL_HELPER} | grep -E 'ELF 64-bit LSB [^,]*executable, ${architecture}'`])
      .withExec(['install', '-D', `target/${target}/debug/${CLI_BINARY}`, `/cli-output/${CLI_BINARY}`])
      .withExec(['install', '-D', `target/${target}/debug/${STRUCTURAL_HELPER}`, `/cli-output/${STRUCTURAL_HELPER}`])
      .withExec(['sh', '-ec', `/cli-output/${CLI_BINARY} --version | sed -En '${CLI_SCHEMA_SED}' > /cli-output/${CLI_SCHEMA_FILE} && test -s /cli-output/${CLI_SCHEMA_FILE}`])
    return builder.directory('/cli-output')
  }

  private requireSourceRevision(sourceRevision: string): void {
    if (!SOURCE_REVISION_PATTERN.test(sourceRevision)) throw new Error(SOURCE_REVISION_INVALID)
  }

  private macosReleaseContainer(source: Directory, macosSdk: Directory, cargoJobs: number): Container {
    return dag.container().from(RUST_IMAGE)
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'python3-venv', 'perl', 'make', 'pkg-config', 'cmake', 'file'])
      .withExec(['python3', '-m', 'venv', '/opt/zig'])
      .withExec(['/opt/zig/bin/pip', 'install', `ziglang==${CLI_ZIG_VERSION}`])
      .withFile(`${TOOLCHAIN_PATH}/${TOOLCHAIN_FILE}`, source.file(TOOLCHAIN_FILE))
      .withWorkdir(TOOLCHAIN_PATH)
      .withExec(['python3', '-c', `import subprocess, tomllib; config = tomllib.load(open('rust-toolchain.toml', 'rb'))['toolchain']; subprocess.run(['rustup', 'toolchain', 'install', config['channel'], '--profile', config['profile'], '--target', '${DAEMON_MACOS_TARGET}'], check=True)`])
      .withEnvVariable('RUSTUP_TOOLCHAIN', RUST_TOOLCHAIN)
      .withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))
      .withExec(['cargo', 'install', '--locked', '--version', CLI_ZIGBUILD_VERSION, 'cargo-zigbuild'])
      .withEnvVariable('CARGO_ZIGBUILD_PYTHON_PATH', '/opt/zig/bin/python')
      .withEnvVariable('SDKROOT', '/opt/macos-sdk')
      .withEnvVariable('MACOSX_DEPLOYMENT_TARGET', MACOS_DEPLOYMENT_TARGET)
      .withEnvVariable('OPENSSL_STATIC', '1')
      .withEnvVariable('LIBZ_SYS_STATIC', '1')
      .withMountedDirectory('/opt/macos-sdk', macosSdk)
      .withExec(['sh', '-ec', 'test -f "$SDKROOT/usr/include/stdio.h" && test -f "$SDKROOT/usr/lib/libSystem.tbd"'])
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(CARGO_CACHE_LOCK_LINKS)
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)
      .withMountedCache(CARGO_GIT_PATH, dag.cacheVolume(CARGO_GIT_VOLUME))
      .withWorkdir('/src')
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: RUST_SOURCE }))
  }

  @func()
  async gpuiMacosReleaseBinary(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    macosSdk: Directory,
    sourceRevision: string,
    accountRelayUrl: string = '',
    releaseTag: string = '',
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.gpuiMacosReleaseBinaryBody(source, macosSdk, sourceRevision, accountRelayUrl, releaseTag)
  }

  private async gpuiMacosReleaseBinaryBody(
    source: Directory,
    macosSdk: Directory,
    sourceRevision: string,
    accountRelayUrl: string,
    releaseTag: string,
  ): Promise<Directory> {
    const app = await this.gpuiMacosAppBody(source, macosSdk, sourceRevision, accountRelayUrl, releaseTag)
    const daemons = await this.gpuiMacosDaemonsBody(source, sourceRevision)
    return this.gpuiMacosJoined(source, app, daemons, sourceRevision, undefined, macosSdk)
  }

  @func()
  async gpuiMacosApp(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    macosSdk: Directory,
    sourceRevision: string,
    accountRelayUrl: string = '',
    releaseTag: string = '',
    cargoJobs: number = 0,
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.gpuiMacosAppBody(source, macosSdk, sourceRevision, accountRelayUrl, releaseTag, cargoJobs)
  }

  private async gpuiMacosAppBody(
    source: Directory,
    macosSdk: Directory,
    sourceRevision: string,
    accountRelayUrl: string,
    releaseTag: string,
    requestedJobs: number = 0,
  ): Promise<Directory> {
    this.requireSourceRevision(sourceRevision)
    const { cargoJobs, linkJobs } = await this.probedReleaseSizing(source, requestedJobs)
    const target = MACOS_EXPERIMENTAL_TARGET
    const architecture = MACOS_ARCHITECTURES[target]
    if (architecture === undefined) throw new Error(MACOS_TARGET_UNSUPPORTED)
    const features = GPUI_FEATURES.map((feature) => `${GPUI_PACKAGE}/${feature}`).join(',')
    const builder = this.withCargoTargetCache(this.macosReleaseContainer(source, macosSdk, cargoJobs), MACOS_RELEASE_VOLUME)
      .with(withBuildCommit(sourceRevision))
      .with(withAccountRelayUrl(accountRelayUrl))
      .with(withReleaseTag(releaseTag))
      .with(withHeavyRustcLimit(await this.probedHeavyRustcThreads(source, requestedJobs)))
      .with(withInstalledGpuiBinaries(
        `zigbuild --locked --${GPUI_PROFILE} -p ${GPUI_PACKAGE} -p ${CLI_PACKAGE} -p engine-git -p ${DAEMON_PACKAGE} --target ${target} --features ${features},${CLI_MACOS_CROSS_FEATURE}`,
        [...MACOS_APP_EXECUTABLES, DAEMON_BINARY],
        linkJobs,
        `target/${target}/${GPUI_PROFILE}`,
        `Mach-O 64-bit ${architecture} executable`,
        GPUI_MACOS_OUTPUT,
      ))
    const metadata = { sourceRevision, target, package: GPUI_PACKAGE, profile: GPUI_PROFILE, features: GPUI_FEATURES, toolchain: RUST_TOOLCHAIN, macosDeploymentTarget: MACOS_DEPLOYMENT_TARGET }
    const contents = `${GPUI_MACOS_OUTPUT}/${MACOS_APP_CONTENTS}`
    const assemble = [
      ...MACOS_APP_EXECUTABLES.map((name) => `install -D -m 0755 ${GPUI_MACOS_OUTPUT}/${name} ${contents}/MacOS/${name}`),
      `install -D -m 0644 ${ICON_SOURCE_DIRECTORY}/icon.icns ${contents}/Resources/icon.icns`,
      `version=$(grep -m 1 '^version = ' Cargo.toml | cut -d '"' -f 2)`,
      `sed -e "s/@APP_ID@/${APP_ID}/" -e "s/@MINIMUM_SYSTEM_VERSION@/${MACOS_DEPLOYMENT_TARGET}/" -e "s/@REVISION@/${sourceRevision}/" -e "s/@RELEASE_TAG@/${releaseTag}/" -e "s/@VERSION@/$version/" packaging/macos/Info.plist.template > ${contents}/Info.plist`,
    ]
    await timedStep(GPUI_BINARY_STEP, () => builder.sync())
    return this.gpuiReleaseOutput(builder, GPUI_MACOS_OUTPUT, metadata, sourceRevision, assemble, MACOS_APP_BUNDLE)
      .withDirectory(GPUI_CLI_DIRECTORY, builder.withExec(['sh', '-ec', cliSchemaFromSource(GPUI_MACOS_OUTPUT)]).directory(GPUI_MACOS_OUTPUT), { include: [CLI_SCHEMA_FILE] })
      .withFile(`${MACOS_APP_DAEMON_DIRECTORY}/${DAEMON_BINARY}`, builder.file(`${GPUI_MACOS_OUTPUT}/${DAEMON_BINARY}`))
      .withDirectory(`${MACOS_APP_CONTENTS}/Resources`, withNotices(dag.directory(), source))
  }

  @func()
  async gpuiMacosDaemons(@argument({ ignore: SOURCE_IGNORE }) source: Directory, sourceRevision: string, target: string = ''): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.gpuiMacosDaemonsBody(source, sourceRevision, target)
  }

  private async gpuiMacosDaemonsBody(source: Directory, sourceRevision: string, target: string = ''): Promise<Directory> {
    this.requireSourceRevision(sourceRevision)
    const artifacts = await this.nativeDaemonProbeArtifacts(source, await this.nativeMuslTarget(), sourceRevision)
    let daemons = dag.directory()
      .withFile(MACOS_DAEMON_VERIFIER, artifacts.verifier)
      .withFile(MACOS_DAEMON_NATIVE_PROBE, artifacts.daemon)
      .withNewFile(MACOS_DAEMON_PROBE_PLATFORM, `${await dag.defaultPlatform()}\n`)
      .withNewFile(MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
    await timedStep(DAEMON_PROBE_STEP, () => daemons.sync())
    const targets = target === '' ? MACOS_PACKAGE_DAEMON_TARGETS.filter((known) => known !== DAEMON_MACOS_TARGET) : [target]
    for (const daemonTarget of targets) {
      daemons = daemons.withDirectory(daemonTarget, await this.daemonBuildBody(source, daemonTarget, undefined, sourceRevision))
    }
    return daemons
  }

  private async gpuiMacosJoined(source: Directory, app: Directory, daemons: Directory, sourceRevision: string, lore?: Directory, macosSdk?: Directory): Promise<Directory> {
    const helper = lore ?? await this.gpuiLoreHelperBody(source, LORE_HELPER_MACOS_TARGET, sourceRevision, macosSdk)
    await this.requirePartRevisions([app, daemons, helper], sourceRevision, MACOS_PART_REVISION_MISMATCH)
    let packaged = app.withoutDirectory(MACOS_APP_DAEMON_DIRECTORY)
      .withFile(`${MACOS_APP_CONTENTS}/MacOS/${LORE_HELPER_BINARY}`, helper.file(LORE_HELPER_BINARY), { permissions: 0o755 })
      .withFile(`${MACOS_APP_CONTENTS}/Resources/${LORE_HELPER_NOTICES}`, helper.file(LORE_HELPER_NOTICES))
    for (const daemonTarget of MACOS_PACKAGE_DAEMON_TARGETS) {
      const bundle = daemonTarget === DAEMON_MACOS_TARGET
        ? await this.macosDaemonBundleBody(source, app, daemons)
        : daemons.directory(daemonTarget)
      packaged = packaged.withDirectory(`${MACOS_APP_CONTENTS}/Resources/${DAEMON_RESOURCE_DIRECTORY}/${daemonTarget}`, bundle)
    }
    await timedStep(PACKAGE_STEP, () => packaged.sync())
    return packaged
  }

  private async macosDaemonBundleBody(source: Directory, app: Directory, daemons: Directory): Promise<Directory> {
    const executable = { permissions: 0o755 }
    const recorded = (await daemons.file(MACOS_DAEMON_PROBE_PLATFORM).contents()).trim()
    const platform = [ENGINE_PLATFORM_AMD64, ENGINE_PLATFORM_ARM64].find((known) => known === recorded)
    if (platform === undefined) throw new Error(MACOS_PART_PLATFORM_UNKNOWN)
    const assembled = dag.container({ platform }).from(PYTHON_IMAGE)
      .withFile(`${DAEMON_MACOS_OUTPUT}/${DAEMON_BINARY}`, app.file(`${MACOS_APP_DAEMON_DIRECTORY}/${DAEMON_BINARY}`), executable)
      .withFile(DAEMON_VERIFY_TOOL, daemons.file(MACOS_DAEMON_VERIFIER), executable)
      .withFile(DAEMON_NATIVE_PROBE_TOOL, daemons.file(MACOS_DAEMON_NATIVE_PROBE), executable)
      .withFile('/src/Cargo.toml', source.file('Cargo.toml'))
      .withFile('/src/daemon_bundle.py', source.file('tools/ci/daemon_bundle.py'))
      .withExec(['python3', '/src/daemon_bundle.py', DAEMON_MACOS_OUTPUT, DAEMON_MACOS_TARGET, '/src/Cargo.toml', DAEMON_VERIFY_TOOL, DAEMON_NATIVE_PROBE_TOOL])
    await timedStep(`daemon-${DAEMON_MACOS_TARGET}`, () => assembled.sync())
    return assembled.directory(DAEMON_MACOS_OUTPUT)
  }

  @func()
  async gpuiLinuxApp(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    sourceRevision: string,
    accountRelayUrl: string = '',
    releaseTag: string = '',
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.gpuiLinuxAppBody(source, sourceRevision, accountRelayUrl, releaseTag)
  }

  @func()
  async gpuiLinuxReleaseBinary(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    sourceRevision: string,
    accountRelayUrl: string = '',
    releaseTag: string = '',
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    const app = await this.gpuiLinuxAppBody(source, sourceRevision, accountRelayUrl, releaseTag)
    return this.gpuiLinuxJoined(source, app, sourceRevision)
  }

  private async gpuiLinuxJoined(source: Directory, app: Directory, sourceRevision: string, lore?: Directory): Promise<Directory> {
    const helper = lore ?? await this.gpuiLoreHelperBody(source, GPUI_LINUX_TARGET, sourceRevision)
    await this.requirePartRevisions([app, helper], sourceRevision, LINUX_PART_REVISION_MISMATCH)
    return app
      .withFile(`${LINUX_SHARE_DIRECTORY}/doc/gitvane/${LORE_HELPER_NOTICES}`, helper.file(LORE_HELPER_NOTICES))
      .withFile(LORE_HELPER_BINARY, helper.file(LORE_HELPER_BINARY), { permissions: 0o755 })
  }

  private async gpuiLinuxAppBody(source: Directory, sourceRevision: string, accountRelayUrl: string, releaseTag: string): Promise<Directory> {
    this.requireSourceRevision(sourceRevision)
    const { cargoJobs, linkJobs } = await this.probedReleaseSizing(source)
    const architecture = CLI_LINUX_ARCHITECTURES[GPUI_LINUX_TARGET]
    const builder = this.withGnuGateLinker(this.rustToolchainContainer(source, cargoJobs, GPUI_LINUX_RELEASE_VOLUME))
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${GPUI_LINUX_TARGET}' || { echo '${GPUI_LINUX_HOST_MISMATCH}' >&2; exit 1; }`])
      .with(withBuildCommit(sourceRevision))
      .with(withAccountRelayUrl(accountRelayUrl))
      .with(withReleaseTag(releaseTag))
      .with(withHeavyRustcLimit(await this.probedHeavyRustcThreads(source)))
      .with(withInstalledGpuiBinaries(`build --locked --${GPUI_PROFILE} -p ${GPUI_PACKAGE} --features ${GPUI_FEATURES.join(',')}`, [GPUI_PACKAGE], linkJobs, `target/${GPUI_PROFILE}`, `ELF 64-bit LSB.*${architecture}`, GPUI_LINUX_OUTPUT))
    const metadata = { sourceRevision, target: GPUI_LINUX_TARGET, package: GPUI_PACKAGE, profile: GPUI_PROFILE, features: GPUI_FEATURES, toolchain: RUST_TOOLCHAIN }
    const icons = Object.entries(LINUX_ICON_SIZES).map(([size, file]) => `install -D -m 0644 ${ICON_SOURCE_DIRECTORY}/${file} ${GPUI_LINUX_OUTPUT}/${LINUX_SHARE_DIRECTORY}/icons/hicolor/${size}/apps/${APP_ID}.png`)
    const assemble = [`install -D -m 0644 packaging/linux/gitvane.desktop ${GPUI_LINUX_OUTPUT}/${LINUX_SHARE_DIRECTORY}/applications/gitvane.desktop`, ...icons]
    const sidecars = await sidecarBundle(source, SIDECAR_ARCHITECTURE, false)
    await Promise.all([
      timedStep(GPUI_BINARY_STEP, () => builder.sync()),
      timedStep(SIDECAR_STEP, () => sidecars.sync()),
    ])
    const bundled = this.gpuiReleaseOutput(builder, GPUI_LINUX_OUTPUT, metadata, sourceRevision, assemble, LINUX_SHARE_DIRECTORY)
      .withFile(GPUI_PACKAGE, builder.file(`${GPUI_LINUX_OUTPUT}/${GPUI_PACKAGE}`))
      .withDirectory(`${LINUX_SHARE_DIRECTORY}/doc/gitvane`, withNotices(dag.directory(), source))
      .withDirectory(SIDECAR_PART, sidecars)
    await timedStep(PACKAGE_STEP, () => bundled.sync())
    return bundled
  }

  @func()
  async gpuiLinuxCli(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    sourceRevision: string,
    accountRelayUrl: string = '',
    releaseTag: string = '',
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    this.requireSourceRevision(sourceRevision)
    return this.gpuiLinuxCliBody(source, sourceRevision, accountRelayUrl, releaseTag, await this.probedReleaseSizing(source))
  }

  private async gpuiLinuxCliBody(source: Directory, sourceRevision: string, accountRelayUrl: string, releaseTag: string, sizing: ReleaseSizing): Promise<Directory> {
    const built = await this.cliBuildLinuxBody(source, MUSL_TARGET_X86_64, sourceRevision, undefined, accountRelayUrl, { ...sizing, releaseTag })
    await timedStep(STATIC_CLI_STEP, () => built.sync())
    return built.withNewFile(MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
  }

  private async requirePartRevisions(parts: Directory[], sourceRevision: string, mismatch: string): Promise<void> {
    for (const part of parts) {
      if ((await part.file(MACOS_SOURCE_REVISION_FILE).contents()).trim() !== sourceRevision) throw new Error(mismatch)
    }
  }

  @func()
  async gpuiLinuxDeb(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    sourceRevision: string,
    accountRelayUrl: string = '',
    releaseTag: string = '',
    app?: Directory,
    cli?: Directory,
    daemons?: Directory,
    lore?: Directory,
  ): Promise<Directory> {
    if ((app === undefined) !== (cli === undefined) || (app === undefined) !== (daemons === undefined) || (app === undefined && lore !== undefined)) throw new Error(LINUX_PARTS_INCOMPLETE)
    this.requireSourceRevision(sourceRevision)
    let release: Directory
    let staticCli: Directory
    let daemon: Directory
    if (app !== undefined && cli !== undefined && daemons !== undefined) {
      await this.requirePartRevisions([app, cli, daemons], sourceRevision, LINUX_PART_REVISION_MISMATCH)
      release = await this.gpuiLinuxJoined(source, app, sourceRevision, lore)
      staticCli = cli
      daemon = daemons.directory(MUSL_TARGET_X86_64)
    } else {
      await this.fetchCargoRegistry(source)
      const cargoJobs = Math.max(1, Math.floor(await this.probedCargoJobs(source) / 2))
      ;[release, staticCli] = await Promise.all([
        this.gpuiLinuxReleaseBinary(source, sourceRevision, accountRelayUrl, releaseTag),
        this.gpuiLinuxCliBody(source, sourceRevision, accountRelayUrl, releaseTag, { cargoJobs, linkJobs: cargoJobs }),
      ])
      daemon = await this.daemonBuildBody(source, MUSL_TARGET_X86_64, undefined, sourceRevision)
    }
    const version = debVersion(releaseTag)
    const control = ['Package: gitvane', `Version: ${version.control}`, `Architecture: ${GPUI_DEB_ARCHITECTURE}`, 'Maintainer: GitVane', `Depends: ${GPUI_DEB_DEPENDS}`, `Conflicts: ${GPUI_DEB_CONFLICTS}`, 'Description: GitVane desktop Git client and gv command line', ''].join('\n')
    const requirements = dag.container().from(RUST_IMAGE)
      .withFile('/app', release.file(GPUI_PACKAGE))
      .withExec(['sh', '-ec', LINUX_REQUIREMENTS])
      .file('/system-requirements.txt')
    const programs = [CLI_BINARY, STRUCTURAL_HELPER]
    const build = [
      `install -D -m 0755 /release/${GPUI_PACKAGE} /full/bin/${GPUI_PACKAGE}`,
      ...programs.flatMap((name) => ['/full', '/cli'].map((root) => `install -D -m 0755 /cli-build/${name} ${root}/bin/${name}`)),
      ...['/full', '/cli'].map((root) => `install -D -m 0755 /release/${LORE_HELPER_BINARY} ${root}/bin/${LORE_HELPER_BINARY}`),
      `cp -r /release/${LINUX_SHARE_DIRECTORY} /full/share`,
      `install -D -m 0644 /system-requirements.txt /full/share/doc/gitvane/system-requirements.txt`,
      `mkdir -p /cli/share/doc /deb/usr`,
      ...SIDECAR_PROGRAMS.map((name) => `install -D -m 0755 /release/${SIDECAR_PART}/${name} /full/${SIDECAR_INSTALL_DIRECTORY}/${name}`),
      `install -m 0644 /release/${SIDECAR_PART}/manifest.json /full/${SIDECAR_INSTALL_DIRECTORY}/manifest.json`,
      `cp -r /release/${SIDECAR_PART}/licenses /full/share/doc/gitvane/sidecar-licenses`,
      `install -D -m 0755 /daemon/${DAEMON_BINARY} /full/${LINUX_DAEMON_INSTALL_DIRECTORY}/${DAEMON_BINARY}`,
      `install -m 0644 /daemon/manifest.json /full/${LINUX_DAEMON_INSTALL_DIRECTORY}/manifest.json`,
      `cp -r /release/${LINUX_SHARE_DIRECTORY}/doc/gitvane /cli/share/doc/gitvane`,
      `cp -r /full/bin /full/lib /full/share /deb/usr/`,
      `install -D -m 0644 /packaging/linux/apparmor/gitvane /full/share/gitvane/apparmor/gitvane`,
      `install -D -m 0644 /packaging/linux/apparmor/gitvane /deb/etc/apparmor.d/gitvane`,
      ...DEB_MAINTAINER_SCRIPTS.map((name) => `install -D -m 0755 /packaging/linux/apparmor/${name} /deb/DEBIAN/${name}`),
      `echo ${APPARMOR_PROFILE} > /deb/DEBIAN/conffiles`,
      `mkdir -p /out`,
      `dpkg-deb --build --root-owner-group /deb /out/gitvane_${version.file}_${GPUI_DEB_ARCHITECTURE}.deb`,
      ...[['/full', APP_LINUX_ARCHIVE, 'bin lib share'], ['/cli', CLI_LINUX_ARCHIVE, 'bin share']].map(([root, archive, tops]) => `(cd ${root} && find ${tops} -type f | LC_ALL=C sort | tar --owner=0 --group=0 --numeric-owner -czf /out/${archive} -T -)`),
      `cd /out && sha256sum -- *.deb *.tar.gz > SHA256SUMS`,
    ].join('\n')
    const packaged = dag.container().from(DEB_IMAGE)
      .withDirectory('/release', release)
      .withDirectory('/cli-build', staticCli)
      .withDirectory('/daemon', daemon)
      .withFile('/system-requirements.txt', requirements)
      .withDirectory('/packaging', source.directory('packaging'))
      .withNewFile('/deb/DEBIAN/control', control)
      .withExec(['sh', '-ec', build])
    const output = packaged.directory('/out')
    const smoke = [
      `apt-get update`,
      `mkdir -p /etc/apparmor.d && echo '# ${EARLIER_PROFILE_MARKER}' > ${APPARMOR_PROFILE}`,
      `apt-get install -y --no-install-recommends apparmor /deb/*.deb`,
      `grep -qF '${EARLIER_PROFILE_MARKER}' ${APPARMOR_PROFILE}.dpkg-old`,
      `dpkg-query -W -f='\${Conffiles}' gitvane | grep -qF ' ${APPARMOR_PROFILE} '`,
      `apparmor_parser -Q -K ${APPARMOR_PROFILE}`,
      `dpkg --compare-versions "$(dpkg-query -W -f='\${Version}' gitvane)" gt ${FIRST_PACKAGE_VERSION}`,
      `test -x /usr/bin/${GPUI_PACKAGE}`,
      `test -x /usr/bin/${CLI_BINARY}`,
      `test -x /usr/bin/${STRUCTURAL_HELPER}`,
      `test -x /usr/bin/${LORE_HELPER_BINARY}`,
      `test -s /usr/share/doc/gitvane/${LORE_HELPER_NOTICES}`,
      `test -f /usr/share/applications/gitvane.desktop`,
      `for file in ${Object.keys(LINUX_ICON_SIZES).map((size) => `/usr/share/icons/hicolor/${size}/apps/${APP_ID}.png`).join(' ')}; do test -f $file; done`,
      `test -f ${APPARMOR_PROFILE}`,
      `if ldd /usr/bin/${GPUI_PACKAGE} /usr/bin/${LORE_HELPER_BINARY} | grep 'not found'; then exit 1; fi`,
      sidecarSmoke('/usr'),
      daemonSmoke('/usr'),
      APP_SMOKE,
      CLI_SMOKE,
      `apt-get remove -y gitvane`,
    ].join('\n')
    const debSmoke = dag.container().from(DEB_IMAGE)
      .withDirectory('/deb', output, { include: ['*.deb'] })
      .withExec(['sh', '-ec', smoke])
    const cliSmoke = dag.container().from(MUSL_RUNTIME_IMAGE)
      .withFile(`/dist/${CLI_LINUX_ARCHIVE}`, output.file(CLI_LINUX_ARCHIVE))
      .withExec(['sh', '-ec', `tar -xzf /dist/${CLI_LINUX_ARCHIVE} -C /usr/local\n${CLI_SMOKE}`])
    const appSmoke = dag.container().from(APP_SMOKE_IMAGE)
      .withExec(['dnf', 'install', '-y', '--setopt=install_weak_deps=False', 'tar', 'gzip', ...APP_SMOKE_PACKAGES])
      .withFile(`/dist/${APP_LINUX_ARCHIVE}`, output.file(APP_LINUX_ARCHIVE))
      .withExec(['sh', '-ec', [`tar -xzf /dist/${APP_LINUX_ARCHIVE} -C /usr/local`, `if ldd /usr/local/bin/${GPUI_PACKAGE} | grep 'not found'; then exit 1; fi`, sidecarSmoke('/usr/local'), daemonSmoke('/usr/local'), APP_SMOKE, CLI_SMOKE].join('\n')])
    await Promise.all([debSmoke, cliSmoke, appSmoke].map((check) => check.sync()))
    return dag.directory()
      .withDirectory('/', output)
      .withNewFile(MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
  }

  @func()
  async gpuiMacosBundle(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    sourceRevision: string,
    sourceDateEpoch: string,
    macosSdk?: Directory,
    certificate?: Secret,
    certificatePassword?: Secret,
    appStoreConnectApiKey?: Secret,
    accountRelayUrl: string = '',
    app?: Directory,
    daemons?: Directory,
    releaseTag: string = '',
    lore?: Directory,
  ): Promise<Directory> {
    if (certificate !== undefined && certificatePassword === undefined) throw new Error('Apple certificate password is required')
    if (appStoreConnectApiKey !== undefined && certificate === undefined) throw new Error('Apple notarization requires a signing certificate')
    const codesign = MACOS_CODESIGN_BUILDS[await dag.defaultPlatform()]
    if (codesign === undefined) throw new Error(MACOS_CODESIGN_PLATFORM_UNSUPPORTED)
    if ((app === undefined) !== (daemons === undefined) || (app === undefined && lore !== undefined)) throw new Error(MACOS_PARTS_INCOMPLETE)
    this.requireSourceRevision(sourceRevision)
    let binary: Directory
    if (app !== undefined && daemons !== undefined) {
      binary = await this.gpuiMacosJoined(source, app, daemons, sourceRevision, lore, macosSdk)
    } else {
      if (macosSdk === undefined) throw new Error(MACOS_SDK_REQUIRED)
      await this.fetchCargoRegistry(source)
      binary = await this.gpuiMacosReleaseBinaryBody(source, macosSdk, sourceRevision, accountRelayUrl, releaseTag)
    }
    const release = `apple-codesign-${MACOS_CODESIGN_VERSION}-${codesign.triple}`
    const url = `https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign%2F${MACOS_CODESIGN_VERSION}/${release}.tar.gz`
    let signer = this.diskImageContainer(source, sourceDateEpoch, ['ca-certificates', 'curl'])
      .withDirectory(`/bundle/${MACOS_APP_BUNDLE}`, binary.directory(MACOS_APP_BUNDLE))
      .withFile('/tools/gpui_macos_sign.sh', source.file('tools/ci/gpui_macos_sign.sh'))
      .withFile('/tools/gpui_macos_validate.py', source.file('tools/ci/gpui_macos_validate.py'))
      .withFile('/tools/daemon_bundle.py', source.file('tools/ci/daemon_bundle.py'))
      .withFile('/tools/Cargo.toml', source.file('Cargo.toml'))
      .withFile('/tools/macos-entitlements.plist', source.file('tools/macos-entitlements.plist'))
      .withExec(['sh', '-ec', `curl -fsSL '${url}' -o /tmp/rcodesign.tar.gz && echo '${codesign.sha256}  /tmp/rcodesign.tar.gz' | sha256sum -c - && tar -xzf /tmp/rcodesign.tar.gz -C /tmp '${release}/rcodesign' && install -m 0755 '/tmp/${release}/rcodesign' /usr/local/bin/rcodesign`])
    if (certificate !== undefined && certificatePassword !== undefined) {
      signer = signer
        .withMountedSecret('/run/secrets/apple-certificate-base64', certificate)
        .withMountedSecret('/run/secrets/apple-certificate-password', certificatePassword)
    }
    if (appStoreConnectApiKey !== undefined) signer = signer.withMountedSecret('/run/secrets/app-store-connect-api-key', appStoreConnectApiKey)
    const signed = signer.withExec(['sh', '/tools/gpui_macos_sign.sh', `/bundle/${MACOS_APP_BUNDLE}`, '/out', MACOS_APP_BUNDLE])
    return signed.directory('/out').withNewFile(MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
  }

  @func()
  async gpuiMacosDiskImage(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    app: Directory,
    sourceDateEpoch: string,
  ): Promise<Directory> {
    return this.diskImageContainer(source, sourceDateEpoch, [])
      .withDirectory(`/bundle/${MACOS_APP_BUNDLE}`, app)
      .withExec(['sh', '-ec', `mkdir /out && cd /out && python3 /tools/gpui_macos_dmg.py /bundle/${MACOS_APP_BUNDLE} GitVane.dmg && sha256sum -- *.dmg > SHA256SUMS`])
      .directory('/out')
  }

  private diskImageContainer(source: Directory, sourceDateEpoch: string, packages: string[]): Container {
    return DISK_IMAGE_TOOLS.reduce(
      (container, tool) => container.withFile(`/tools/${tool}`, source.file(`tools/ci/${tool}`)),
      dag.container().from(PYTHON_IMAGE),
    )
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', XORRISO_PACKAGE, ...packages])
      .withEnvVariable('SOURCE_DATE_EPOCH', sourceDateEpoch)
  }

  private gpuiReleaseOutput(builder: Container, output: string, metadata: object, sourceRevision: string, assemble: string[], bundle: string): Directory {
    const installed = builder
      .withExec(['sh', '-ec', assemble.join('\n')])
      .withWorkdir(output)
      .withExec(['sh', '-ec', `sha256sum ${GPUI_PACKAGE} > ${GPUI_CHECKSUM_FILE}`])
    return dag.directory()
      .withFile(GPUI_CHECKSUM_FILE, installed.file(`${output}/${GPUI_CHECKSUM_FILE}`))
      .withDirectory(bundle, installed.directory(`${output}/${bundle}`))
      .withNewFile(GPUI_METADATA_FILE, `${JSON.stringify(metadata, null, 2)}\n`)
      .withNewFile(MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
  }

  @func()
  async companionIosLib(@argument({ ignore: SOURCE_IGNORE }) source: Directory, packageName: string): Promise<Directory> {
    if (!PACKAGE_NAME_PATTERN.test(packageName)) throw new Error('iPhone library package must be a package name')
    await this.fetchCargoRegistry(source)
    const library = `lib${packageName.replaceAll('-', '_')}.a`
    const headers = dag.container().from(PYTHON_IMAGE)
      .withExec(['pip', 'install', '--target', '/zig', `ziglang==${CLI_ZIG_VERSION}`])
      .directory(IOS_ZIG_HEADERS)
    const build = [
      ...IOS_TARGETS.flatMap((target) => [
        `cargo rustc --locked --release -p ${packageName} --lib --crate-type staticlib --target ${target}`,
        `install -D -m 0644 target/${target}/release/${library} ${COMPANION_IOS_OUTPUT}/${target}/lib${COMPANION_IOS_MODULE}.a`,
      ]),
      `cargo run --locked -p ${packageName} --features ${IOS_BINDGEN_FEATURE} --bin ${IOS_BINDGEN_BINARY} -- target/${IOS_DEVICE_TARGET}/release/${library} /bindings --swift-sources --headers --modulemap --module-name ${packageName.replaceAll('-', '_')}FFI --modulemap-filename module.modulemap`,
      `install -D -m 0644 -t ${COMPANION_IOS_OUTPUT}/headers /bindings/*.h /bindings/module.modulemap`,
      `install -m 0644 -T /bindings/*.swift ${COMPANION_IOS_OUTPUT}/${COMPANION_IOS_MODULE}.swift`,
    ].join('\n')
    // iroh-relay also declares a cdylib; cargo builds it and nothing uses it.
    const builder = IOS_TARGETS.reduce(
      (container, target) => container.withEnvVariable(`CARGO_TARGET_${target.replaceAll('-', '_').toUpperCase()}_LINKER`, IOS_DISCARDED_LINK),
      this.rustToolchainContainer(source, (await this.probedReleaseSizing(source)).cargoJobs, COMPANION_IOS_VOLUME),
    )
    return builder
      .withNewFile(IOS_DISCARDED_LINK, '#!/bin/sh\nset -e\nwhile [ "$1" != -o ]; do shift; done\n: > "$2"\n', { permissions: 0o755 })
      .withExec(['rustup', 'target', 'add', ...IOS_TARGETS])
      .withDirectory(`${IOS_HEADER_ROOT}/usr/include`, headers)
      .withEnvVariable('SDKROOT', IOS_HEADER_ROOT)
      .withEnvVariable('TARGET_CC', 'clang')
      .withEnvVariable('IPHONEOS_DEPLOYMENT_TARGET', IOS_DEPLOYMENT_TARGET)
      .withExec(['sh', '-ec', build])
      .directory(COMPANION_IOS_OUTPUT)
  }

  @func()
  async failureSessionProbe(runId: string): Promise<string> {
    return failureSessionProbe(runId)
  }

  @func()
  async inspectFailureSessionProbe(runId: string): Promise<string> {
    return inspectFailureSessionProbe(runId)
  }

}
