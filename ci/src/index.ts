import { CacheSharingMode, Container, Directory, File, Secret, type Platform, argument, dag, func, object } from '@dagger.io/dagger'
import { failureSessionProbe, inspectFailureSessionProbe } from './failure-probe.js'
import { guestImage } from './guest_image.js'
import { nixPackage } from './nix_package.js'
import { sidecarBundle } from './sidecar_bundle.js'
import { AUTO_SIZING, sizeGate, sizeOptimizedTestJobs, sizeReleaseBuild, sizeRustTestThreads, type EngineCapacity } from './resource-sizing.js'
import { CARGO_LANE_NAMES, FAST_VERIFY_LANE_NAMES, PRODUCTION_CHECK_LANE, VERIFY_LANE_NAMES } from './verify-lane-names.js'
import { verifyLanes } from './verify-lanes.js'
import shardPaths from './sharded_cargo_paths.json' with { type: 'json' }

const YOUTRACK_IMAGE = 'python:3.13-trixie'
const E2E_SOURCE = 'tools/e2e'
const E2E_CA_PATH = '/run/secrets/incus-ca.pem'
const E2E_CERT_PATH = '/run/secrets/incus-client.crt'
const E2E_KEY_PATH = '/run/secrets/incus-client.key'
const E2E_PUBLIC_KEY_PATH = '/run/gitvane/e2e.pub'
const E2E_INCUS_PROJECT = 'default'
const YOUTRACK_TESTS = 'tools/youtrack/tests'
const RUST_TOOLCHAIN = '1.98.0'
const RUST_IMAGE = `rust:${RUST_TOOLCHAIN}-bookworm`
const MOLD_PACKAGE = 'mold=1.10.1+dfsg-1'
const GPUI_LINUX_PACKAGES = ['libxkbcommon-dev', 'libxkbcommon-x11-dev', 'libwayland-dev', 'libxcb1-dev', 'libx11-dev', 'libx11-xcb-dev', 'libvulkan-dev', 'libfontconfig-dev', 'libfreetype-dev']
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
const CLI_MUSL_CROSS_FEATURE = `${CLI_PACKAGE}/musl-cross`
const CLI_MUSL_STATIC_LINK = '(statically linked|static-pie linked)'
const CLI_ZIGBUILD_VERSION = '0.23.3'
const CARGO_DENY_VERSION = '0.19.9'
const CLI_ZIG_VERSION = '0.16.0'
const MACOS_DEPLOYMENT_TARGET = '11.0'
const TAURI_MACOS_EXPERIMENTAL_TARGET = CLI_MACOS_TARGET
const TAURI_MACOS_EXPERIMENTAL_OUTPUT = '/tauri-macos-experimental-output/ngg'
const TAURI_MACOS_SOURCE_REVISION_FILE = 'source-revision.txt'
const GPUI_PACKAGE = 'gitvane-gpui'
const GPUI_FEATURES = ['runtime-shaders']
const GPUI_MACOS_OUTPUT = '/gpui-macos-output'
const GPUI_LINUX_TARGET = 'x86_64-unknown-linux-gnu'
const GPUI_LINUX_OUTPUT = '/gpui-linux-output'
const GPUI_LINUX_HOST_MISMATCH = 'gpui-linux-release-binary requires an x86_64 Linux engine host'
const GPUI_METADATA_FILE = 'build-metadata.json'
const GPUI_CHECKSUM_FILE = `${GPUI_PACKAGE}.sha256`
const DAEMON_MACOS_TARGET = CLI_MACOS_TARGET
const DAEMON_BINARY = 'gitvane-daemon'
const DAEMON_PROBE_TIMEOUT_SECONDS = '15'
const MUSL_DAEMON_TEST_DEBUG = '0'
const MUSL_DAEMON_TEST_STRIP = 'symbols'
const DAEMON_MACOS_OUTPUT = '/daemon-macos-output'
const DAEMON_LINUX_TARGETS = ['x86_64-unknown-linux-musl', 'aarch64-unknown-linux-musl']
const TAURI_MACOS_ARCHITECTURES: Record<string, string | undefined> = { 'aarch64-apple-darwin': '(arm64|aarch64)' }
const TAURI_MACOS_TARGET_UNSUPPORTED = 'macOS Tauri builds support only aarch64-apple-darwin'
const TAURI_LINUX_TARGETS = ['aarch64-unknown-linux-gnu', 'x86_64-unknown-linux-gnu']
const TAURI_LINUX_SIDECAR_ARCH: Record<string, string | undefined> = {
  'aarch64-unknown-linux-gnu': 'aarch64-linux',
  'x86_64-unknown-linux-gnu': 'x86_64-linux',
}
const TAURI_LINUX_TARGET_UNSUPPORTED = 'Native Linux Tauri builds support only aarch64/x86_64 GNU targets; cross-compilation is unavailable'
const TAURI_LINUX_BUNDLES = 'deb,appimage'
const TAURI_CLI = '/src/node_modules/@tauri-apps/cli/tauri.js'
const TAURI_STRUCTURAL_HELPER = 'gitvane-structural-helper'
const SCOPE_AUDIT_PACKAGE = 'ngg'
const SCOPE_AUDIT_TEST_TARGET = 'ngg_integration'
const SCOPE_AUDIT_FILTER = 'repository_scope_coverage::'
const TAURI_STRUCTURAL_HELPER_BUNDLE = `/src/src-tauri/binaries/${TAURI_STRUCTURAL_HELPER}`
const TAURI_CLI_BUNDLE = `/src/src-tauri/binaries/${CLI_BINARY}`
const TAURI_CONFIG = 'src-tauri/tauri.conf.json'
const TAURI_ICONS = 'src-tauri/icons'
const TAURI_BUNDLE_OUTPUT = '/tauri-bundle'
const TAURI_APPIMAGE_APPDIR = 'GitVane.AppDir'
const TAURI_APPIMAGE_APPDIR_VARIABLE = 'GITVANE_APPIMAGE_APPDIR'
const TAURI_APPIMAGE_PATCHELF = '/src/tools/ci/appimage_patchelf.py'
const MACOS_CODESIGN_VERSION = '0.29.0'
const MACOS_CODESIGN_SHA256 = '4af92c87ddf52f5f2d1258a3b4e56c7dcb8f1b2468df744976c5f139e031961f'
const MACOS_DMG_COMMIT = '3d3581c3dfa304a59b0a91915229285805b43ff6'
const TAURI_SMOKE_IMAGE = 'debian:bookworm'
const TAURI_SMOKE_PACKAGES = ['xvfb', 'xauth', 'dbus', 'python3']
const TAURI_E2E_PROFILE_ENV = 'GITVANE_E2E_PROFILE'
const TAURI_E2E_PROFILE_ENABLED = '1'
const DESKTOP_SMOKE = 'tools/ci/desktop_smoke.py'
const MACOS_APP_BUNDLE = 'tools/ci/macos_app_bundle.py'
const BUNDLE_NOTICES_CHECK = 'tools/ci/check_bundle_notices.py'
const SIDECAR_BUNDLE_CHECK = 'tools/ci/check_sidecar_bundle.py'
const SOURCE_REVISION_PATTERN = /^[0-9a-f]{40}$/
const BUILD_COMMIT_VARIABLE = 'GITVANE_BUILD_COMMIT'
const BUILD_COMMIT_LENGTH = 10
const SOURCE_REVISION_INVALID = 'source revision must be a 40-character lowercase Git commit ID'
const NODE_IMAGE = 'node:22-bookworm'
const AGENTQ_WEB_IMAGE = 'node:24-bookworm'
const PNPM_CACHE_PATH = '/root/.local/share/pnpm/store'
const PNPM_CACHE_VOLUME = 'ngg-pnpm-store'
const PNPM_STORE_SETTING = 'pnpm_config_store_dir'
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
const CARGO_GIT_PATH = '/usr/local/cargo/git'
const CARGO_GIT_VOLUME = 'ngg-cargo-git'
const CARGO_TARGET_PATH = '/src/target'
const CARGO_CONTENT_FRESHNESS = '/src/tools/ci/cargo_cache_freshness.py'
const CARGO_CACHE_PREFIX = `ngg-cargo-target-${RUST_IMAGE.split('-')[0].replace(':', '-')}`
const CARGO_TARGET_VOLUME = `${CARGO_CACHE_PREFIX}-default`
const CARGO_SHARDED_TEST_VOLUME = `${CARGO_CACHE_PREFIX}-sharded-tests-snapshot-v1`
const CARGO_GENERATED_TYPES_VOLUME = `${CARGO_CACHE_PREFIX}-generated-types`
const CARGO_TAURI_MCP_VOLUME = `${CARGO_CACHE_PREFIX}-tauri-mcp`
const CARGO_NATIVE_BUILD_VOLUME_PREFIX = `${CARGO_CACHE_PREFIX}-native-build`
const CARGO_CLI_BUILD_VOLUME_PREFIX = `${CARGO_CACHE_PREFIX}-cli-build`
const CARGO_MACOS_BUILD_VOLUME_PREFIX = `${CARGO_CACHE_PREFIX}-macos-build`
const CARGO_DEBUG_MCP_PROFILE = 'debug-mcp'
const RUST_HOST_PREFIX = 'host: '
const RUST_HOST_UNKNOWN = 'The engine Rust toolchain did not report a native host target'
const TAURI_WDIO_PACKAGES = ['xvfb', 'xauth', 'dbus', 'git', 'xdotool', 'python3']
const CARGO_RELEASE_DEFAULT_PROFILE = 'release-default'
const CARGO_SNAPSHOT = ['python3', '/src/tools/ci/cargo_test_targets.py']
const SHARDED_CARGO_TESTS = '/src/tools/ci/sharded_cargo_tests.py'
const PACKAGE_TEST_RUNNER = '/src/tools/ci/package_test.py'
const SHARDED_TEST_COPY_ROOT = shardPaths.copyRoot
const RUST_TEST_MANIFEST = '/tmp/rust-test-manifest.json'
const LEASE_TEST_MANIFEST = '/tmp/lease-test-manifest.json'
const RUST_TEST_SHARDS = 4
const MAX_CONCURRENT_TEST_SHARDS = 2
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
const ROOT_SSH_OWNERSHIP_TEST = 'stale_hook_gates_are_swept_before_the_next_push'
const ROOT_ONLY_TESTS = [
  { package: STORE_PACKAGE, target: STORE_INTEGRATION_TEST, name: `${STORE_PERMISSION_TEST_PREFIX}${ROOT_OWNERSHIP_TEST}` },
  { package: 'git-engine', target: 'git_engine_integration', name: `ssh_transport::${ROOT_SSH_OWNERSHIP_TEST}` },
]
const ROOT_ONLY_SKIP_ARGS = ROOT_ONLY_TESTS.flatMap(test => ['--skip', test.name])
const RUST_SOURCE = ['CLAUDE.md', 'src/constants/branchHealth.ts', 'src/stores/**', 'src/components/organisms/*.vue', 'src/components/views/*.vue', 'src/composables/*.ts', 'ci/tests/test_consolidated_integration_targets.py', 'Cargo.toml', 'Cargo.lock', 'LICENSE', 'NOTICE', 'THIRD_PARTY_NOTICES.txt', 'deny.toml', 'ci/tests/fixtures/gpl3/**', 'rustfmt.toml', 'rust-toolchain.toml', 'crates/**', 'nix/guest-conflict-bundle-reader.py', 'nix/guest-layer-build.py', 'nix/guest-commands.json', 'nix/guest-egress.py', 'nix/egress-timeouts.json', 'nix/guest-inbox.h', 'nix/guest-input.h', 'nix/guest-mcp-channel.h', 'nix/guest-profile-control.h', 'nix/guest-sha256.h', 'nix/guest-mcp-relay.c', 'nix/guest-preview-proxy.c', 'nix/guest-task-service.c', 'nix/agent-guest-image.nix', 'nix/gitvane-gpui.nix', 'flake.nix', 'nix/verify-guest-kernel.py', 'src-tauri/**', 'tools/benchmarks/microvm/**', 'tools/e2e/**', 'tools/tauri-mcp/vendor/**', 'vendor/git2/**', 'vendor/libgit2-sys/**', 'vendor/gpui-*/**', 'vendor/PINS.toml', 'tools/ci/**', 'tools/agent-queue/agentq_gate.py', 'tools/macos-dev-codesign-runner.sh', 'ci/src/index.ts', 'ci/src/sharded_cargo_paths.json', 'ci/src/guest_image.ts', 'ci/src/resource-sizing.ts', 'ci/src/verify-lane-names.ts', '.github/rulesets/verified-protected-branches.json', '.github/workflows/*.yml', 'Makefile']
const FRONTEND_SOURCE = ['package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml', 'vite.config.ts', 'tsconfig*', 'eslint*', 'postcss.config.cjs', 'tailwind.config.ts', 'src/**', 'qa/**/*.ts', 'index.html']
const FRONTEND_TEST_SOURCE = ['crates/shared-errors/src/agent_run.rs', 'crates/shared-errors/src/agent_tooling.rs', 'crates/shared-errors/src/code.rs', 'crates/store/src/schema.rs', 'crates/workspace-runtime/src/preview_react_adapter.js', 'crates/workspace-runtime/src/vue_preview_adapter.js', 'crates/agents/src/microvm/preview_svelte_adapter.js', 'crates/agents/src/microvm/preview_svelte_plugin.mjs', 'crates/shared-types/src/**', 'src-tauri/src/**', 'src-tauri/capabilities/**', 'src-tauri/tauri*.conf.json', 'crates/shared-types/src/remote_connect.rs', 'crates/shared-types/src/remote_protocol.rs', 'crates/shared-types/src/remote_path.rs', 'crates/shared-types/src/review_order.rs', 'crates/shared-types/src/ipc_refusal.rs', 'crates/shared-types/src/dependency_insights.rs', 'crates/git-engine/src/stack_restack/replay.rs', 'crates/gitvane-core/src/stack_commands.rs', 'crates/shared-errors/src/stack.rs']
const VITEST_FAILURE_SUMMARY = 'tools/ci/vitest_failure_summary.mjs'
const VITEST_FAILURE_REPORT = '/tmp/vitest-results.json'
const VITEST_OUTPUT_LOG = '/tmp/vitest-output.log'
const VITEST_OUTPUT_TAIL_LINES = 80
const VITEST_GATE_WORKERS = 2
const ESLINT_SOURCE = ['**/*.js', '**/*.mjs', '**/*.cjs', '**/*.ts', '**/*.tsx', '**/*.mts', '**/*.cts', '**/*.vue']
const ESLINT_SOURCE_IGNORE = ['vendor/**', 'dist/**', 'docs/**', 'node_modules/**', 'src/types/generated/**', 'src-tauri/**', 'ci/**', 'tools/agent-queue/web/**', 'tools/tauri-mcp/**', '.claude/**', 'crates/**']
const ESLINT_INSTALL_SOURCE = ['package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml']
const AGENTQ_SOURCE = ['tools/agent-queue/**']
const AGENTQ_SOURCE_IGNORE = ['tools/agent-queue/web/**']
const YOUTRACK_SOURCE = ['tools/youtrack/**', '.claude/hooks/guard-yt.py', '.claude/hooks/shell_commands.py', '.claude/hooks/session-start.sh']
const HOOK_SOURCE = ['.claude/hooks/**', '.codex/hooks/**', 'tools/shims/**', 'Makefile']
const HOOK_TESTS = '.claude/hooks/tests'
const SHIM_TESTS = 'tools/shims/tests'
const DOC_TESTS = 'docs/tests'
const CI_TOOL_TESTS = 'tools/ci/tests'
const PARALLEL_UNITTEST = 'tools/ci/parallel_unittest.py'
const discoveryProbe = (root: string, subject: string) =>
  `import unittest; suite = unittest.defaultTestLoader.discover('${root}'); ` +
  `assert suite.countTestCases() > 0, 'no ${subject} tests discovered'`
const CI_TEST_SOURCE = ['rust-toolchain.toml', '.claude/hooks/**', '.github/rulesets/verified-protected-branches.json', '.github/workflows/verify.yml', '.github/workflows/guest-image.yml', 'ci/src/**', 'ci/src/index.ts', 'ci/src/guest_arch.ts', 'ci/src/guest_image.ts', 'ci/src/sidecar_bundle.ts', 'flake.nix', 'flake.lock', 'nix/**', 'ci/src/resource-sizing.ts', 'ci/src/verify-lanes.ts', 'ci/src/verify-lane-names.ts', 'ci/tests/**', 'tools/e2e/**', 'tools/benchmarks/indexed_history_scale.js', 'tools/benchmarks/microvm/**', 'tools/benchmarks/README.md', 'crates/**/tests/**', 'crates/gitvane-core/tests', 'crates/agents/tests/**', 'tools/tauri-mcp/vendor/**/tests/**', 'tools/ci/**', 'tools/ci/gate.py', 'tools/ci/lane_population.py', 'package.json', 'pnpm-lock.yaml', 'crates/*/Cargo.toml', 'crates/providers/remote/Cargo.toml', 'crates/agents/src/lib.rs', 'crates/agent-mcp/Cargo.toml', 'crates/agent-mcp/src/**', 'crates/agent-mcp/tests/*.rs', 'crates/agent-mcp/tests/agent-mcp/main.rs', 'crates/cli/Cargo.toml', 'crates/cli/src/commands/mod.rs', 'crates/cli/tests/*.rs', 'crates/cli/tests/cli/main.rs', 'crates/cli/tests/stash.rs', 'crates/daemon-binding/tests/worker_binding.rs', 'crates/daemon/tests/**', 'crates/providers/remote/tests/daemon_artifact.rs', 'crates/git-engine/Cargo.toml', 'crates/**/src/**', 'crates/git-engine/tests/*.rs', 'crates/git-engine/tests/git-engine/main.rs', 'crates/git-engine/tests/ssh_transport.rs', 'crates/git-engine/tests/stashes.rs', 'crates/store/Cargo.toml', 'crates/store/src/schema.rs', 'crates/store/tests/*.rs', 'crates/store/tests/store/main.rs', 'crates/store/tests/sql_permissions.rs', 'crates/providers/Cargo.toml', 'crates/providers/tests/*.rs', 'crates/providers/tests/providers/main.rs', 'crates/shared-types/Cargo.toml', 'crates/shared-types/tests/*.rs', 'crates/shared-types/tests/shared-types/main.rs', 'crates/workspace-runtime/Cargo.toml', 'crates/workspace-runtime/tests/*.rs', 'crates/workspace-runtime/tests/workspace-runtime/main.rs', 'src-tauri/**', 'src-tauri/Cargo.toml', 'src-tauri/src/dev/generate_types.rs', 'src-tauri/src/lib.rs', 'src-tauri/tests/*.rs', 'src-tauri/tests/ngg/main.rs', 'Cargo.toml', 'Cargo.lock', 'tools/tauri-wdio/README.md', 'tools/tauri-wdio/run.mjs', 'crates/shared-types/src/remote_protocol.rs', 'qa/ipc-mock.ts', 'src/**', 'src/stores/**', 'CLAUDE.md', 'README.md', '.github/workflows/desktop-bundles.yml', 'docs/architecture-plan.md', 'docs/install-testers.md', 'docs/remote-host-transport.md', 'docs/tests/**', 'Makefile', 'eslint.config.js', 'tsconfig.json', 'vite.config.ts', 'tools/tauri-wdio/**']
const SOURCE_FILTER_PROBE = '/source-filter-probe'
const SOURCE_FILTER_PATHS = ['src/control.ts', 'tools/youtrack/yt', '.claude/hooks/guard-yt.py', '.claude/hooks/shell_commands.py', '.claude/hooks/session-start.sh', '.claude/briefs/control.md', '.claude/worktrees/agent-probe/src/types/generated/bindings.ts', '.claude/worktrees/agent-probe/tools/agent-queue/web/broken.test.mjs', '.claude/worktrees/agent-probe/.git']
const SOURCE_IGNORE = ['.DS_Store', '**/.DS_Store', '.claude/worktrees', '.claude/worktrees/**', '.git', '.direnv', '**/target', '**/node_modules', '**/__pycache__', '**/.pnpm-store', '**/dist', '**/.next', '**/.vinext', '**/.wrangler', '**/*.tsbuildinfo', '.env*', '.gate.*', 'crates/providers/graphql/octokit/**', '!crates/providers/graphql/octokit/schema.graphql']
const AGENTQ_WEB_SOURCE = 'tools/agent-queue/web'
const AGENTQ_WEB_WORKDIR = '/app'
const AGENTQ_WEB_LOCKFILE = '/app/pnpm-lock.yaml'
const AGENTQ_WEB_LOCKFILE_EMPTY = 'tools/agent-queue/web/pnpm-lock.yaml: generation produced no nonempty lockfile'
const AGENTQ_WEB_LOCKFILE_INVALID = 'tools/agent-queue/web/pnpm-lock.yaml: lockfile does not satisfy manifests or dependency resolution failed'
const PNPM_LOCKFILE = '/src/pnpm-lock.yaml'
const CARGO_LOCKFILE = '/src/Cargo.lock'
const GENERATED_TYPES_PATH = '/src/src/types/generated'
const GENERATED_BINDINGS_PATH = `${GENERATED_TYPES_PATH}/bindings.ts`
const IPC_BINDINGS_CONTRACT = '/src/tools/ci/contracts/ipc-bindings-v1.json'
const IPC_BINDINGS_CONTRACT_OUTPUT = '/ipc-bindings-contract.json'
const IPC_BINDINGS_CONTRACT_TOOL = '/src/tools/ci/ipc_bindings_contract.py'
const IPC_BASELINE_BINDINGS_PATH = '/ipc-baseline-bindings.ts'
const IPC_REBASELINE_TICKET = /^NGG-[1-9][0-9]*$/
const MUSL_IMAGE = 'rust:1.98-alpine3.23@sha256:4743b6231029d726d7a0f81d730a7c9f4eff23225a4499c01e275efb5e260235'
const MUSL_RUNTIME_IMAGE = 'alpine:3.23@sha256:fd791d74b68913cbb027c6546007b3f0d3bc45125f797758156952bc2d6daf40'
const MUSL_PACKAGES = ['build-base', 'musl-dev', 'pkgconf', 'openssl-dev', 'openssl-libs-static', 'zlib-dev', 'zlib-static', 'python3', 'git']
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
const CARGO_FETCH_TARGETS = [MUSL_TARGET_AARCH64, MUSL_TARGET_X86_64, ...Object.keys(TAURI_MACOS_ARCHITECTURES)]
const MUSL_GATED_TEST_SOURCE = 'crates/daemon/tests/ssh_owned_process.rs'
const MUSL_DAEMON_TESTS = ['probe', 'process', 'dependency_boundary', 'prepare_bootstrap', 'owned_process', 'ssh_owned_process']
const MUSL_POPULATION_SOURCES = ['crates/daemon/tests/prepare_bootstrap.rs', MUSL_GATED_TEST_SOURCE]
const POPULATION_SOURCE_SEPARATOR = ','
const DAEMON_ARTIFACT_TEST = 'daemon_artifact'
const DAEMON_ARTIFACT_SHARED_TYPES = 'shared-types'
const DAEMON_ARTIFACT_REMOTE = 'providers-remote'
const DAEMON_PACKAGE = 'gitvane-daemon'
const APP_PACKAGE = 'ngg'
const APP_GENERATE_TYPES_FEATURE = `${APP_PACKAGE}/generate-types`
const PRODUCTION_CHECKS = [['-p', APP_PACKAGE, '--features', APP_GENERATE_TYPES_FEATURE], ['-p', CLI_PACKAGE], ['-p', DAEMON_PACKAGE]]
const DAEMON_CACHE_PREFIX = 'ngg-daemon'
const DAEMON_RELEASE_PROFILE = 'daemon-release'
const DAEMON_DEV_PROFILE = 'dev'
const DAEMON_DEV_OUTPUT = 'debug'
const DAEMON_DEV_GUEST_PINS_PATH = '/opt/gitvane-dev-guest-pins.txt'
const DAEMON_EXPECTED_GUEST_PINS_PATH = '/expected-guest-pins.txt'
const DAEMON_RELEASE_GUEST_PINS_SOURCE = 'crates/workspace-runtime/src/guest_image_pins.txt'
const DEV_GUEST_IMAGE_PINS_VARIABLE = 'GITVANE_DEV_GUEST_IMAGE_PINS'
const DAEMON_DEV_PROFILE_OVERRIDES: [string, string][] = [['CARGO_PROFILE_DEV_OPT_LEVEL', '2'], ['CARGO_PROFILE_DEV_DEBUG', '0'], ['CARGO_PROFILE_DEV_STRIP', 'symbols']]
const GUEST_PINS_RELEASE_LTO_VARIABLE = 'CARGO_PROFILE_RELEASE_LTO'
const GUEST_PINS_RELEASE_LTO = 'off'
const DAEMON_RELEASE_CACHE = `rust-1.98-${DAEMON_RELEASE_PROFILE}`
const TAURI_MACOS_RELEASE_LTO = 'thin'
const TAURI_MACOS_RELEASE_CODEGEN_UNITS = '16'
const TAURI_MACOS_RELEASE_PROFILE_OVERRIDES: [string, string][] = [['CARGO_PROFILE_RELEASE_LTO', TAURI_MACOS_RELEASE_LTO], ['CARGO_PROFILE_RELEASE_CODEGEN_UNITS', TAURI_MACOS_RELEASE_CODEGEN_UNITS]]
const DAEMON_MUSL_CROSS_FEATURE = 'musl-cross'
const DAEMON_STAGED_BUNDLE = '/staged-bundle'
const DAEMON_VERIFY_TOOL = '/opt/daemon/verify_daemon_bundle'
const DAEMON_ZIG_CC_FILE = 'zigcc-musl'
const DAEMON_ZIG_CC = `/opt/zig/${DAEMON_ZIG_CC_FILE}`
const DAEMON_ZIG_CC_MODE = '755'
const DAEMON_CROSS_PACKAGES = ['py3-pip', 'perl']
const DAEMON_OPENSSL_VENDOR_ENABLED = '0'
const DAEMON_TEST_CACHE = 'rust-1.98-test'
const CARGO_REAL_ACCEPTANCE = 'tools/ci/acceptance/run_parallel.py'
const CARGO_REAL_ACCEPTANCE_JOBS = '1'
const SOAK_SCRIPT = 'tools/ci/soak.py'
const MAX_SOAK_RUNS = 2_147_483_647
const PACKAGE_NAME_PATTERN = /^[A-Za-z0-9][A-Za-z0-9_-]*$/
const LANE_TEST_TARGET_PATTERN = /^[A-Za-z0-9_]+$/
const LANE_GATE_BUDGET_MINUTES = 15
const LANE_GATE_BUDGET_MS = LANE_GATE_BUDGET_MINUTES * 60_000
const LANE_GATE_BUDGET_EXCEEDED = `lane gate exceeded the ${LANE_GATE_BUDGET_MINUTES} minute wall clock budget`

interface LaneGate {
  packageName: string
  testTargets: string[]
}
const REMOTE_LIVE_PACKAGE = 'providers-remote'
const REMOTE_BOOTSTRAP_TEST = 'ssh_bootstrap'
const MICROVM_MEASUREMENT_PACKAGE = 'agents'
const MICROVM_MEASUREMENT_TEST = 'agents_integration'
const REMOTE_LIVE_COMPILER_ARTIFACT = 'compiler-artifact'
const E2E_FIXTURE_PACKAGE = 'git-engine'
const E2E_FIXTURE_BINARY = 'e2e_fixtures'
const LANE_POPULATION = ['python3', '/src/tools/ci/lane_population.py']
const LANE_TARGETS = ['python3', '/src/tools/ci/lane_targets.py']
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

function withMacosReleaseProfile(container: Container): Container {
  return TAURI_MACOS_RELEASE_PROFILE_OVERRIDES.reduce((overridden, [name, value]) => overridden.withEnvVariable(name, value), container)
}

function withBuildCommit(commit: string): (container: Container) => Container {
  return container => commit === '' ? container : container.withEnvVariable(BUILD_COMMIT_VARIABLE, commit)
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

  constructor(cacheSlot: string = '') {
    this.cacheSlot = cacheSlot
  }

  private cargoTargetVolume(name: string): string {
    return this.cacheSlot ? `${name}-slot-${this.cacheSlot}` : name
  }

  @func()
  async guestImage(@argument({ ignore: SOURCE_IGNORE }) source: Directory, arch: string = '', rebuild: boolean = false): Promise<Directory> {
    return guestImage(source, arch, rebuild)
  }

  @func()
  async sidecarBundle(@argument({ ignore: SOURCE_IGNORE }) source: Directory, arch: string = ''): Promise<Directory> {
    return sidecarBundle(source, arch)
  }

  /**
   * Builds one flake package for Linux in the pinned nix container and returns its output listing.
   */
  @func()
  async nixPackage(@argument({ ignore: SOURCE_IGNORE }) source: Directory, packageName: string, arch: string = ''): Promise<string> {
    return nixPackage(source, packageName, arch)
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
    return dag.container().from(YOUTRACK_IMAGE)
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
    return dag.container().from(YOUTRACK_IMAGE)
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
    const output = await dag.container().from(YOUTRACK_IMAGE)
      .withFile(CAPACITY_PROBE_PATH, source.file(RESOURCE_OBSERVATION_PATH))
      .withEnvVariable(CAPACITY_PROBE_RUN_ID_VARIABLE, probeRunId)
      .withExec(['python3', CAPACITY_PROBE_PATH, '--capacity'])
      .stdout()
    return JSON.parse(output) as EngineCapacity
  }

  private async probedCargoJobs(source: Directory, override: number = AUTO_SIZING): Promise<number> {
    return sizeGate(await this.engineCapacity(source), override).cargoJobs
  }

  private async probedReleaseCargoJobs(source: Directory): Promise<number> {
    return sizeReleaseBuild(await this.engineCapacity(source))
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
    const options = cacheVolume === CARGO_SHARDED_TEST_VOLUME ? { sharing: CacheSharingMode.Locked } : {}
    return container
      .withEnvVariable('NGG_CARGO_CACHE_TARGET', CARGO_TARGET_PATH)
      .withMountedCache(CARGO_TARGET_PATH, dag.cacheVolume(this.cargoTargetVolume(cacheVolume)), options)
      .withExec(['python3', CARGO_CONTENT_FRESHNESS, 'install'])
  }

  private muslContainer(source: Directory, target: string, cacheVolume: string, cargoJobs: number): Container {
    const targetEnvironment = target.toUpperCase().replaceAll('-', '_')
    const packaged = dag.container({ platform: this.muslPlatform(target) })
      .from(MUSL_IMAGE)
      .withExec(['apk', 'add', '--no-cache', ...MUSL_PACKAGES])
    const container = this.withMuslCFlags(this.withInstalledToolchain(packaged, source), target)
      .withEnvVariable('OPENSSL_STATIC', '1')
      .withEnvVariable('OPENSSL_NO_VENDOR', '1')
      .withEnvVariable('LIBZ_SYS_STATIC', '1')
      .withEnvVariable(`CARGO_TARGET_${targetEnvironment}_RUSTFLAGS`, '-C target-feature=+crt-static')
      .withEnvVariable(`CARGO_TARGET_${targetEnvironment}_LINKER`, 'gcc')
      .withEnvVariable('CC', 'gcc')
      .withEnvVariable('AR', 'ar')
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(CARGO_CACHE_LOCK_LINKS)
      .withEnvVariable(CARGO_NET_OFFLINE, CARGO_NET_OFFLINE_VALUE)
      .withMountedCache(CARGO_GIT_PATH, dag.cacheVolume(CARGO_GIT_VOLUME))
      .withDirectory('/src', source, { include: RUST_SOURCE })
      .withWorkdir('/src')
    const cached = this.withCargoTargetCache(container, cacheVolume)
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${target}'`])
    return cached.withEnvVariable('CARGO_BUILD_JOBS', String(cargoJobs))
      .withEnvVariable('RUST_TEST_THREADS', String(sizeRustTestThreads(cargoJobs)))
  }

  private muslCrossContainer(container: Container, nativeTarget: string, target: string): Container {
    const targetEnvironment = target.replaceAll('-', '_')
    const zigTarget = MUSL_ZIG_TARGETS[target]
    if (zigTarget === undefined) throw new Error(MUSL_TARGET_UNSUPPORTED)
    return this.withMuslCFlags(container, target)
      .withExec(['apk', 'add', '--no-cache', ...DAEMON_CROSS_PACKAGES])
      .withExec(['python3', '-m', 'venv', '/opt/zig'])
      .withExec(['/opt/zig/bin/pip', 'install', `ziglang==${CLI_ZIG_VERSION}`])
      .withExec(['rustup', 'target', 'add', target])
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
  async daemonBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, devGuestPins?: File): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.daemonBuildBody(source, target, devGuestPins)
  }

  private async daemonBuildBody(source: Directory, target: string, devGuestPins?: File): Promise<Directory> {
    this.muslPlatform(target)
    const nativeTarget = await this.nativeMuslTarget()
    const cross = target !== nativeTarget
    const profile = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_PROFILE
    const output = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_OUTPUT
    const buildOutput = `${CARGO_TARGET_PATH}/${target}/${output}`
    const cache = `${DAEMON_CACHE_PREFIX}-${nativeTarget}-${target}-${DAEMON_RELEASE_CACHE}`
    const nativeBuilder = this.muslContainer(source, nativeTarget, cache, await this.probedReleaseCargoJobs(source))
      .withExec(['cargo', 'build', '--locked', '--profile', DAEMON_RELEASE_PROFILE, '-p', DAEMON_PACKAGE, '--bin', 'verify_daemon_bundle', '--target', nativeTarget])
      .withExec(['install', '-D', `${CARGO_TARGET_PATH}/${nativeTarget}/${DAEMON_RELEASE_PROFILE}/verify_daemon_bundle`, DAEMON_VERIFY_TOOL])
    const base = cross ? this.muslCrossContainer(nativeBuilder, nativeTarget, target) : nativeBuilder
    const builder = (devGuestPins === undefined ? base : base
      .withMountedFile(DAEMON_DEV_GUEST_PINS_PATH, devGuestPins)
      .withEnvVariable(DEV_GUEST_IMAGE_PINS_VARIABLE, DAEMON_DEV_GUEST_PINS_PATH)
      .with(container => DAEMON_DEV_PROFILE_OVERRIDES.reduce((current, [name, value]) => current.withEnvVariable(name, value), container)))
      .withExec([...CARGO_SNAPSHOT, cross ? 'zigbuild' : 'build', '--locked', '--profile', profile, '-p', DAEMON_PACKAGE, '--bins', '--target', target, ...(cross ? ['--features', DAEMON_MUSL_CROSS_FEATURE] : [])])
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
      .withFile('/verify_daemon_bundle', nativeBuilder.file(DAEMON_VERIFY_TOOL))
      .withFile('/daemon_bundle.py', source.file('tools/ci/daemon_bundle.py'))
      .withFile('/Cargo.toml', source.file('Cargo.toml'))
      .withFile('/probe.json', dag.directory().withNewFile('probe.json', probeOutput).file('probe.json'))
      .withFile(DAEMON_EXPECTED_GUEST_PINS_PATH, devGuestPins === undefined ? source.file(DAEMON_RELEASE_GUEST_PINS_SOURCE) : devGuestPins)
      .withExec(['python3', '/daemon_bundle.py', '/bundle', target, '/Cargo.toml', '/verify_daemon_bundle', '/probe.json', DAEMON_EXPECTED_GUEST_PINS_PATH])
    await validator.sync()
    return validator.directory('/bundle')
  }

  @func()
  async muslClippy(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.muslClippyBody(source, runId, cargoJobs)
  }

  private async muslClippyBody(source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    const jobs = await this.probedCargoJobs(source, cargoJobs)
    return this.withLaneRunId(this.muslContainer(source, MUSL_LINT_TARGET, `${DAEMON_CACHE_PREFIX}-${MUSL_LINT_TARGET}-${DAEMON_TEST_CACHE}`, jobs), runId)
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '-p', DAEMON_PACKAGE, '--all-targets', '--target', MUSL_LINT_TARGET, '--', '-D', 'warnings'])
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
      ? ['--test', 'shared_types_integration', '--no-fail-fast', '--', `${DAEMON_ARTIFACT_TEST}::`]
      : ['--test', DAEMON_ARTIFACT_TEST, '--no-fail-fast']
    return [...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', name, '--target', target, ...testArgs]
  }

  @func()
  async muslDaemonTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.muslDaemonTestsBody(source, runId, cargoJobs)
  }

  private async muslDaemonTestsBody(source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    const target = await this.nativeMuslTarget()
    const capacity = await this.engineCapacity(source)
    const jobs = sizeOptimizedTestJobs(sizeGate(capacity, cargoJobs).cargoJobs, capacity)
    return this.withLaneRunId(this.muslContainer(source, target, `${DAEMON_CACHE_PREFIX}-${target}-${DAEMON_TEST_CACHE}`, jobs), runId)
      .withEnvVariable('CARGO_PROFILE_TEST_DEBUG', MUSL_DAEMON_TEST_DEBUG)
      .withEnvVariable('CARGO_PROFILE_TEST_STRIP', MUSL_DAEMON_TEST_STRIP)
      .withExec([...LANE_POPULATION, LANE_POPULATION_PLATFORM, target, MUSL_POPULATION_SOURCES.join(POPULATION_SOURCE_SEPARATOR), '--locked', '-p', DAEMON_PACKAGE, '--target', target, ...MUSL_DAEMON_TESTS.flatMap(name => ['--test', name]), '--no-fail-fast'])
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

  @func()
  tauriMcpLock(@argument({ ignore: SOURCE_IGNORE }) source: Directory): File {
    return this.nodeContainer(source.directory('tools/tauri-mcp'))
      .withEnvVariable('CI', 'true')
      .withExec(['pnpm', 'install', '--lockfile-only', '--ignore-scripts', '--no-frozen-lockfile'])
      .withExec(['pnpm', 'install', '--frozen-lockfile', '--ignore-scripts'])
      .file('/src/pnpm-lock.yaml')
  }

  @func()
  async tauriMcpCargoLock(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<File> {
    await this.fetchCargoRegistry(source)
    return this.tauriMcpCargoLockBody(source)
  }

  private async tauriMcpCargoLockBody(source: Directory): Promise<File> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withExec(['cargo', 'update', '--workspace'])
      .withExec(['sh', '-ec', 'cargo metadata --locked --format-version 1 > /dev/null'])
      .file(CARGO_LOCKFILE)
  }

  @func()
  async tauriMcpTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(
      this.nodeContainer(source.directory('tools/tauri-mcp'))
        .withEnvVariable('CI', 'true')
        .withExec(['pnpm', 'install', '--frozen-lockfile', '--ignore-scripts']),
      runId,
    )
      .withExec(['node', '--test', 'tests/*.test.mjs'])
      .stdout()
  }

  @func()
  async tauriMcpRust(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.tauriMcpRustBody(source)
  }

  private async tauriMcpRustBody(source: Directory): Promise<string> {
    const overlay = await source.file('src-tauri/tauri.mcp.conf.json').contents()
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source), CARGO_TAURI_MCP_VOLUME)
      .withExec([...CARGO_SNAPSHOT, 'check', '--locked', '-p', 'ngg', '--bin', 'ngg'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'ngg', '--features', 'mcp-bridge', '--test', 'ngg_integration', '--', 'mcp_authentication::'])
      .withEnvVariable('TAURI_CONFIG', overlay)
      .withExec([...CARGO_SNAPSHOT, 'check', '--locked', '-p', 'ngg', '--bin', 'ngg', '--features', 'mcp-bridge'])
      .stdout()
  }

  @func()
  async agentqWeb(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    const web = source.directory(AGENTQ_WEB_SOURCE)
    return this.withLaneRunId(
      dag.container()
        .from(AGENTQ_WEB_IMAGE)
        .withDirectory('/app', dag.directory().withFile('package.json', web.file('package.json')).withFile('pnpm-lock.yaml', web.file('pnpm-lock.yaml')).withFile('pnpm-workspace.yaml', web.file('pnpm-workspace.yaml')))
        .withWorkdir('/app')
        .withEnvVariable('CI', 'true')
        .withExec(['corepack', 'enable'])
        .withMountedCache(PNPM_CACHE_PATH, dag.cacheVolume(PNPM_CACHE_VOLUME))
        .withEnvVariable(PNPM_STORE_SETTING, PNPM_CACHE_PATH)
        .withExec(['pnpm', 'install', '--frozen-lockfile'])
        .withDirectory('/app', web),
      runId,
    )
      .withExec(['pnpm', 'run', 'build'])
      .withExec(['pnpm', 'exec', 'tsc', '--noEmit', '--incremental', 'false'])
      .withExec(['pnpm', 'exec', 'eslint', 'app/page.tsx', 'components/organisms/AgentWorkspace.tsx', 'components/organisms/WorkPackageIntake.tsx', 'components/organisms/GlobalCanvas.tsx', 'lib/request.ts', 'components/molecules/PanelDivider.tsx', 'components/organisms/AgentGraph.tsx', 'components/atoms/WorkspaceIcon.tsx', 'lib/workspace.ts', 'lib/flows.ts', 'lib/flow-library.ts', 'lib/flow-navigation.ts', 'components/organisms/FlowsLibrary.tsx', 'components/organisms/FlowsWorkspace.tsx', 'components/organisms/FlowCanvas.tsx', 'components/molecules/AgentsNavigation.tsx', 'components/templates/MetricsTemplate.tsx', 'components/organisms/MetricsOverview.tsx', 'server/flow-store.ts', 'server/live-flow-proxy.ts', 'components/organisms/LiveFlowPanel.tsx'])
      .withExec(['node', '--experimental-strip-types', '--test', 'tests/flows.test.mjs', 'tests/flow-store.test.mjs', 'tests/flow-navigation.test.mjs'])
      .stdout()
  }

  private nodeContainer(source: Directory): Container {
    return dag
      .container()
      .from(NODE_IMAGE)
      .withExec(['corepack', 'enable'])
      .withMountedCache(PNPM_CACHE_PATH, dag.cacheVolume(PNPM_CACHE_VOLUME))
      .withEnvVariable(PNPM_STORE_SETTING, PNPM_CACHE_PATH)
      .withWorkdir('/src')
      .withMountedDirectory('/src', source)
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
        'libwebkit2gtk-4.1-dev',
        'libjavascriptcoregtk-4.1-dev',
        'libgtk-3-dev',
        'libayatana-appindicator3-dev',
        'librsvg2-dev',
        'libsoup-3.0-dev',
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
  async gitCredentialAttributes(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.gitCredentialAttributesBody(source, runId, cargoJobs)
  }

  private async gitCredentialAttributesBody(source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    const command = [
      `PATH=${GIT_CREDENTIAL_PREFIX}/bin:$PATH`,
      'export PATH',
      `test "$(git --version)" = "git version ${GIT_CREDENTIAL_VERSION}"`,
      `exec ${[...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers', '--test', 'providers_integration', '--no-fail-fast', '--', `${GIT_CREDENTIAL_TEST}::`].join(' ')}`,
    ].join('; ')
    return this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs))), runId)
      .withDirectory(GIT_CREDENTIAL_PREFIX, this.gitCredentialBinary())
      .withExec(['sh', '-ec', command])
      .stdout()
  }

  private rawGeneratedTypes(source: Directory, cargoJobs: number): Container {
    return this.rustToolchainContainer(source, cargoJobs, CARGO_GENERATED_TYPES_VOLUME)
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--manifest-path', 'src-tauri/Cargo.toml', '--features', 'generate-types', '--bin', 'generate_types'])
      .withExec([`${CARGO_TARGET_PATH}/debug/generate_types`])
      .withExec(['python3', 'tools/ci/ipc_bindings_freshness.py', 'stamp'])
  }

  private checkedGeneratedTypes(source: Directory, cargoJobs: number): Container {
    return this.rawGeneratedTypes(source, cargoJobs)
      .withExec([
        'python3',
        IPC_BINDINGS_CONTRACT_TOOL,
        'check',
        '--bindings',
        GENERATED_BINDINGS_PATH,
        '--contract',
        IPC_BINDINGS_CONTRACT,
      ])
  }

  private generatedTypes(source: Directory, cargoJobs: number): Directory {
    return this.checkedGeneratedTypes(source, cargoJobs).directory(GENERATED_TYPES_PATH)
  }

  private frontendContainer(source: Directory, cargoJobs: number): Container {
    return this.withGeneratedTypes(
      this.nodeContainer(dag.directory().withDirectory('/', source, { include: FRONTEND_SOURCE })),
      source,
      cargoJobs,
    )
  }

  private withGeneratedTypes(container: Container, source: Directory, cargoJobs: number): Container {
    return container.withMountedDirectory(GENERATED_TYPES_PATH, this.generatedTypes(source, cargoJobs))
  }

  @func()
  lock(@argument({ ignore: SOURCE_IGNORE }) source: Directory): File {
    return this.nodeContainer(source)
      .withEnvVariable('CI', 'true')
      .withExec(['pnpm', 'install', '--lockfile-only', '--no-frozen-lockfile', '--ignore-scripts'])
      .withExec([
        'sh',
        '-ec',
        `test -s ${PNPM_LOCKFILE} || { echo 'pnpm-lock.yaml: generation produced no nonempty lockfile' >&2; exit 1; }`,
      ])
      .withExec([
        'sh',
        '-ec',
        "pnpm install --frozen-lockfile --ignore-scripts || { echo 'pnpm-lock.yaml: lockfile does not satisfy manifests or dependency resolution failed' >&2; exit 1; }",
      ])
      .file(PNPM_LOCKFILE)
  }

  @func()
  webLock(@argument({ ignore: SOURCE_IGNORE }) source: Directory): File {
    return dag.container()
      .from(AGENTQ_WEB_IMAGE)
      .withDirectory(AGENTQ_WEB_WORKDIR, source.directory(AGENTQ_WEB_SOURCE))
      .withWorkdir(AGENTQ_WEB_WORKDIR)
      .withEnvVariable('CI', 'true')
      .withExec(['corepack', 'enable'])
      .withMountedCache(PNPM_CACHE_PATH, dag.cacheVolume(PNPM_CACHE_VOLUME))
      .withEnvVariable(PNPM_STORE_SETTING, PNPM_CACHE_PATH)
      .withExec(['pnpm', 'install', '--lockfile-only', '--no-frozen-lockfile', '--ignore-scripts'])
      .withExec([
        'sh',
        '-ec',
        `test -s ${AGENTQ_WEB_LOCKFILE} || { echo '${AGENTQ_WEB_LOCKFILE_EMPTY}' >&2; exit 1; }`,
      ])
      .withExec([
        'sh',
        '-ec',
        `pnpm install --frozen-lockfile --ignore-scripts || { echo '${AGENTQ_WEB_LOCKFILE_INVALID}' >&2; exit 1; }`,
      ])
      .file(AGENTQ_WEB_LOCKFILE)
  }

  @func()
  async cargoLock(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<File> {
    return this.cargoLockBody(source)
  }

  private async cargoLockBody(source: Directory): Promise<File> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withoutEnvVariable(CARGO_NET_OFFLINE)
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
      .file(CARGO_LOCKFILE)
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
    return this.withGnuGateLinker(this.rustToolchainContainer(source, await this.probedCargoJobs(source)))
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '--workspace', '--all-targets', '--keep-going', '--', '-D', 'warnings'])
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
      .withExec([...LANE_POPULATION, 'consolidated'])
    const shards = await this.runPreparedTestShards(unprivileged, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, jobs)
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
    return this.withStructuralHelper(this.rustTestContainer(container))
      .withExec(invocation.command)
      .stdout()
  }

  private packageTestInvocation(packageName: string, testTarget: string, filter: string = '') {
    const rootTests = ROOT_ONLY_TESTS.filter(test => test.package === packageName && test.target === testTarget)
    const rootOnlyTarget = rootTests.length > 0
    const rootSkips = rootTests.map(test => test.name)
    const resourceBootstrapTest = packageName === REMOTE_LIVE_PACKAGE && testTarget === REMOTE_BOOTSTRAP_TEST
    const filterArgs = rootOnlyTarget
      ? ['--', ...(filter.length === 0 ? [] : [filter]), ...rootSkips.flatMap(name => ['--skip', name])]
      : resourceBootstrapTest ? ['--', ...(filter.length === 0 ? [] : [filter]), '--test-threads=1']
      : filter.length === 0 ? [] : ['--', filter]
    const command = filter.length === 0 && !resourceBootstrapTest
      ? ['python3', PACKAGE_TEST_RUNNER, packageName, testTarget, ...rootSkips]
      : [...CARGO_SNAPSHOT, 'test', '--locked', '-p', packageName, '--test', testTarget, ...filterArgs]
    return { command, rootTests }
  }

  private withStructuralHelper(container: Container): Container {
    return container
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', 'git-engine', '--bin', TAURI_STRUCTURAL_HELPER])
      .withExec(['test', '-x', `target/debug/${TAURI_STRUCTURAL_HELPER}`])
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
  async desktopLeases(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.desktopLeasesBody(source)
  }

  private async desktopLeasesBody(source: Directory): Promise<string> {
    return this.rustToolchainContainer(source, await this.probedCargoJobs(source))
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'ngg', '--lib', 'desktop_'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'ngg', '--test', 'ngg_integration', '--no-fail-fast', '--', 'desktop_workers_uninitialized::', 'desktop_transport::', 'core_commands::', 'context_menu_commands::', 'checkout::', 'ipc_dispatch::', 'jobs::', 'repository_scope::', 'repository_scope_coverage::'])
      .stdout()
  }

  @func()
  async reviewIntegrationTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.reviewIntegrationTestsBody(source, runId)
  }

  private async reviewIntegrationTestsBody(source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source)), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'git-engine', '--test', 'git_engine_integration', '--no-fail-fast', '--', 'local_pull_request::', 'review_diff_evidence::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers', '--test', 'providers_integration', '--no-fail-fast', '--', 'providers_stack_retarget::', 'review_capture::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'review-analysis', '--test', 'reconciliation', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'ngg', '--lib', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'ngg', '--test', 'ngg_integration', '--no-fail-fast', '--', 'repository_scope_coverage::'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'store', '--test', 'store_integration', '--no-fail-fast', '--', 'sql_saved_pr_view_scope::', 'sql_review_analysis::'])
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

  @func()
  async repositoryLeaseTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.repositoryLeaseTestsBody(source, runId, cargoJobs)
  }

  private async repositoryLeaseTestsBody(source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    const jobs = await this.probedCargoJobs(source, cargoJobs)
    const prepared = this.rustTestContainer(this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, jobs, CARGO_SHARDED_TEST_VOLUME)), runId)
      .withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', LEASE_TEST_MANIFEST, 'lease']))
    return this.runPreparedTestShards(prepared, LEASE_TEST_MANIFEST, RUST_TEST_SHARDS, jobs)
  }

  private async runPreparedTestShards(prepared: Container, manifest: string, requestedCount: number, cargoJobs: number): Promise<string> {
    const inventory = JSON.parse(await prepared.file(manifest).contents()) as { mode: string, selected: number, serialSelected: number, selectedBinaries: number, binaries: unknown[] }
    if (!Number.isSafeInteger(inventory.selected) || inventory.selected < 1
      || !Number.isSafeInteger(inventory.serialSelected) || inventory.serialSelected < 0
      || (inventory.mode === 'workspace' && inventory.serialSelected < 1)
      || inventory.serialSelected >= inventory.selected
      || !Number.isSafeInteger(inventory.selectedBinaries) || inventory.selectedBinaries < 1
      || !['workspace', 'lease'].includes(inventory.mode)
      || !Array.isArray(inventory.binaries) || inventory.selectedBinaries > inventory.binaries.length) {
      throw new Error('invalid shard inventory')
    }
    const count = Math.min(requestedCount, inventory.selectedBinaries)
    const concurrentShards = Math.min(count, cargoJobs, MAX_CONCURRENT_TEST_SHARDS)
    const frozen = prepared.withoutMount(CARGO_TARGET_PATH)
      .withDirectory(CARGO_TARGET_PATH, prepared.directory(`${SHARDED_TEST_COPY_ROOT}/${inventory.mode}`))
      .withExec(['chown', '-R', RUST_TEST_USER, CARGO_TARGET_PATH])
    const output = await verifyLanes(Array.from({ length: count }, (_, index) => ({
      name: `shard-${index}`,
      run: () => frozen.withEnvVariable('RUST_TEST_THREADS', String(sizeRustTestThreads(cargoJobs, concurrentShards)))
        .withExec(['python3', SHARDED_CARGO_TESTS, 'run', manifest, String(index), String(count)]).stdout(),
    })), { maxConcurrent: concurrentShards, reportAll: true })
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
    if (inventory.mode === 'lease') return output
    const serial = await frozen.withExec(['python3', SHARDED_CARGO_TESTS, 'run-serial', manifest]).stdout()
    const serialPopulation = [...serial.matchAll(/^LANE_POPULATION serial selected=(\d+) accounted=(\d+) passed=(\d+) ignored=(\d+)$/gm)]
    if (serialPopulation.length !== 1
      || Number(serialPopulation[0][1]) !== inventory.serialSelected
      || Number(serialPopulation[0][2]) !== inventory.serialSelected
      || Number(serialPopulation[0][3]) + Number(serialPopulation[0][4]) !== inventory.serialSelected) {
      throw new Error('serial budget population does not equal the discovered inventory')
    }
    return `${output}\n${serial}`
  }

  private async verifyRepositoryLeaseTests(source: Directory, runId: string, cargoJobs: number, prepared?: Container): Promise<string> {
    if (prepared === undefined) return this.repositoryLeaseTestsBody(source, runId, cargoJobs)
    return this.runPreparedTestShards(prepared, LEASE_TEST_MANIFEST, RUST_TEST_SHARDS, cargoJobs)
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
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'ngg', '--test', 'ngg_integration', '--no-fail-fast', '--', 'lease_settlement_error::', 'pull_request_sync::'])
      .stdout()
  }

  // NGG-302
  @func()
  async watchRecoveryTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.watchRecoveryTestsBody(source, runId)
  }

  private async watchRecoveryTestsBody(source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source)), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'git-engine', '--test', 'git_engine_integration', '--no-fail-fast', '--', 'watch_paths_recovery_roots::'])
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
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', DAEMON_PACKAGE, '--test', 'daemon_unit', '--test', 'owned_process', '--test', 'process', '--test', 'prepare_bootstrap', '--test', 'probe', '--test', 'dependency_boundary', '--test', 'verify_daemon_bundle', '--no-fail-fast'])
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
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '-p', 'agents', '--all-targets', '--', '-D', 'warnings'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'agents', '--lib', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'agents', '--test', 'worker', '--test', 'leases', '--test', 'process', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'daemon-binding', '--test', 'lease_gate', '--test', 'worker_binding', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers-remote', '--test', 'lease_transport', '--test', 'worker_transport', '--no-fail-fast'])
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
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers-remote', '--test', 'ssh_launcher', '--test', 'ssh_staging', '--test', 'ssh_connect', '--test', 'transport', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', REMOTE_LIVE_PACKAGE, '--test', REMOTE_BOOTSTRAP_TEST, '--no-fail-fast', '--', '--test-threads=1'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'ngg', '--lib', 'remote_connections::'])
      .stdout()
  }

  @func()
  async restackRenameMeasurement(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.restackRenameMeasurementBody(source, runId)
  }

  private async restackRenameMeasurementBody(source: Directory, runId: string): Promise<string> {
    if (runId.length === 0) throw new Error('Restack rename measurement run ID is required')
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedReleaseCargoJobs(source)), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '--release', '-p', 'git-engine', '--test', 'git_engine_integration', '--', 'stack_restack_renames::', '--test-threads=1'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '--release', '-p', 'git-engine', '--test', 'git_engine_integration', '--', 'stack_restack_renames::measure_rename_detection_cost', '--exact', '--ignored', '--nocapture', '--test-threads=1'])
      .stdout()
  }

  @func()
  async restackRepresentativeMeasurement(@argument({ ignore: SOURCE_IGNORE }) source: Directory, snapshot: File, runId: string): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.restackRepresentativeMeasurementBody(source, snapshot, runId)
  }

  private async restackRepresentativeMeasurementBody(source: Directory, snapshot: File, runId: string): Promise<string> {
    if (runId.length === 0) throw new Error('Representative restack measurement run ID is required')
    return this.withLaneRunId(this.rustToolchainContainer(source, await this.probedReleaseCargoJobs(source)), runId)
      .withFile('/tmp/restack-snapshot.tar', snapshot)
      .withExec(['sh', '-ec', 'echo "7ff330bb7b35e8fea3fd79616dd7266d2b8824ea768a676e4ca4a239a51064bd  /tmp/restack-snapshot.tar" | sha256sum --check'])
      .withExec(['mkdir', '/tmp/restack-snapshot'])
      .withExec(['tar', '--extract', '--file=/tmp/restack-snapshot.tar', '--directory=/tmp/restack-snapshot', '--no-same-owner'])
      .withEnvVariable('NGG_RESTACK_SNAPSHOT', '/tmp/restack-snapshot')
      .withExec(['sh', '-ec', 'uname -sm; rustc --version'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '--release', '-p', 'git-engine', '--test', 'git_engine_integration', '--', 'stack_restack::representative::measure_project_histories', '--exact', '--ignored', '--nocapture', '--test-threads=1'])
      .stdout()
  }

  @func()
  async historyIndexRangeBenchmark(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string, revisionLabel: string): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.historyIndexRangeBenchmarkBody(source, runId, revisionLabel)
  }

  private async historyIndexRangeBenchmarkBody(source: Directory, runId: string, revisionLabel: string): Promise<string> {
    if (runId.length === 0 || revisionLabel.length === 0) throw new Error('Benchmark run ID and revision label are required')
    return this.rustToolchainContainer(source, await this.probedReleaseCargoJobs(source))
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
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'git-engine', '--test', 'git_engine_integration', '--no-fail-fast', '--', 'history_stream::', 'first_parent_history::', 'seed_header_snapshot::', 'initial_commit_graph::'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'git-engine', '--lib', 'history_topology::tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'store', '--test', 'store_integration', '--', 'commit_index::'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'workspace-runtime', '--lib', 'history_index::tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'ngg', '--lib', 'indexed_read_dispatch_tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'ngg', '--lib', 'history_status_dispatch_tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'ngg', '--test', 'ngg_integration', '--', 'repository_scope_coverage::'])
      .stdout()
  }

  @func()
  async agentqTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(
      dag.container()
        .from(YOUTRACK_IMAGE)
        .withExec(['apt-get', 'update'])
        .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'git', 'make'])
        .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: AGENTQ_SOURCE, exclude: AGENTQ_SOURCE_IGNORE }))
        .withWorkdir('/src'),
      runId,
    )
      .withExec(['python3', '-c', "import unittest; suite = unittest.defaultTestLoader.discover('tools/agent-queue/tests'); assert suite.countTestCases() > 0, 'no AgentQ tests discovered'; result = unittest.TextTestRunner(verbosity=2).run(suite); raise SystemExit(not result.wasSuccessful())"])
      .stdout()
  }

  /**
   * Guard-hook suites. The hooks run host-side in deployment; the
   * gate runs them in this container, since they are host-agnostic
   * Python whose only dependency is git. See NGG-421.
   */
  @func()
  async hookTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(
      dag.container()
        .from(YOUTRACK_IMAGE)
        .withExec(['apt-get', 'update'])
        .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'git'])
        .withDirectory('/src', dag.directory().withDirectory('/', source, { include: HOOK_SOURCE }))
        .withWorkdir('/src')
        .withEnvVariable('LC_ALL', 'C')
        .withExec(['git', 'init', '--quiet'])
        .withExec(['git', 'add', '--', '.claude/hooks/git']),
      runId,
    )
      .withExec(['python3', '-c', discoveryProbe(HOOK_TESTS, 'hook')])
      .withExec(['python3', '-m', 'unittest', 'discover', '-s', HOOK_TESTS])
      .withExec(['python3', '-c', discoveryProbe(SHIM_TESTS, 'shim')])
      .withExec(['python3', '-m', 'unittest', 'discover', '-s', SHIM_TESTS])
      .stdout()
  }

  @func()
  async youtrackTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(
      dag.container()
        .from(YOUTRACK_IMAGE)
        .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: YOUTRACK_SOURCE }))
        .withWorkdir('/src')
        .withEnvVariable('LC_ALL', 'C'),
      runId,
    )
      .withExec(['python3', '-c', discoveryProbe(YOUTRACK_TESTS, 'YouTrack')])
      .withExec(['python3', '-m', 'unittest', 'discover', '-s', YOUTRACK_TESTS])
      .stdout()
  }

  @func()
  async ciTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    const crossSerialization = this.withLaneRunId(
      dag.container()
        .from(NODE_IMAGE)
        .withDirectory('/src', source, { include: ['ci/package.json', 'ci/src/index.ts', 'ci/tests/daemon-cross.test.mjs', 'ci/tests/cli-cross.test.mjs'] })
        .withWorkdir('/src')
        .withExec(['npm', 'install', '--prefix', 'ci', '--ignore-scripts', '--no-package-lock', '--no-audit', '--no-fund'])
        .withExec(['node', '--test', 'ci/tests/daemon-cross.test.mjs'])
        .withExec(['node', '--test', 'ci/tests/cli-cross.test.mjs']),
      runId,
    )
    await crossSerialization.sync()
    const apparmor = this.withLaneRunId(
      dag.container()
        .from('ubuntu:24.04')
        .withExec(['apt-get', 'update'])
        .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'apparmor'])
        .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: CI_TEST_SOURCE }))
        .withWorkdir('/src')
        .withExec(['apparmor_parser', '-Q', '-K', 'src-tauri/linux/apparmor/gitvane']),
      runId,
    )
    await apparmor.sync()
    let probe = dag.directory()
    for (const path of SOURCE_FILTER_PATHS) {
      probe = probe.withNewFile(path, 'NGG-118 intentionally invalid probe content\n')
    }
    return this.withLaneRunId(
      dag.container()
        .from(NODE_IMAGE)
        .withExec(['apt-get', 'update'])
        .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'git', 'make', 'python3'])
        .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: CI_TEST_SOURCE }))
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/original`, probe)
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/source`, dag.directory().withDirectory('/', probe, { exclude: SOURCE_IGNORE }))
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/eslint`, dag.directory().withDirectory('/', probe, { include: ESLINT_SOURCE, exclude: ESLINT_SOURCE_IGNORE }))
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/youtrack`, dag.directory().withDirectory('/', probe, { include: YOUTRACK_SOURCE }))
        .withEnvVariable('NGG_SOURCE_FILTER_PROBE', SOURCE_FILTER_PROBE)
        .withWorkdir('/src'),
      runId,
    )
      .withExec(['node', '--experimental-strip-types', '--test', 'ci/tests/verify-lanes.test.mjs', 'ci/tests/resource-sizing.test.mjs', 'ci/tests/guest-image.test.mjs', 'ci/tests/sidecar-bundle.test.mjs', 'ci/tests/vitest-failure-summary.test.mjs'])
      .withExec(['node', '--test', 'tools/ci/tests/cache_slots.test.mjs'])
      .withExec(['node', '--test', 'tools/e2e/tests/test_indexed_history_scale.mjs'])
      .withExec(['python3', '-c', "import unittest; suite = unittest.defaultTestLoader.discover('ci/tests'); assert suite.countTestCases() > 0, 'no CI tests discovered'; result = unittest.TextTestRunner(verbosity=2).run(suite); raise SystemExit(not result.wasSuccessful() or any(test.id().startswith('test_source_filters.MountedSourceFilters.') for test, _ in result.skipped))"])
      .withExec(['python3', '-c', discoveryProbe(DOC_TESTS, 'architecture docs')])
      .withExec(['python3', '-m', 'unittest', 'discover', '-s', DOC_TESTS])
      .withExec(['python3', '-c', "import unittest; loader = unittest.defaultTestLoader; patterns = ('test_drivers.py', 'test_run_gv.py', 'test_auto_fast.py', 'test_auto_scale_ui.py', 'test_auto_scale_incus.py'); suite = unittest.TestSuite(loader.discover('tools/e2e/tests', pattern=pattern) for pattern in patterns); assert suite.countTestCases() >= 19, 'missing E2E driver tests'; result = unittest.TextTestRunner(verbosity=2).run(suite); raise SystemExit(not result.wasSuccessful() or bool(result.skipped))"])
      .stdout()
  }

  private async macosClippy(source: Directory, macosSdk: Directory, runId: string, cargoJobs: number): Promise<string> {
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
    return this.withLaneRunId(this.withCargoTargetCache(container, CARGO_MACOS_BUILD_VOLUME_PREFIX), runId)
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '--workspace', '--all-targets', '--target', CLI_MACOS_TARGET, '--', '-D', 'warnings'])
      .stdout()
  }

  private async productionCheck(source: Directory, runId: string, cargoJobs: number): Promise<string> {
    return PRODUCTION_CHECKS.reduce(
      (container, selection) => container.withExec([...CARGO_SNAPSHOT, 'check', '--locked', ...selection]),
      this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, cargoJobs)), runId),
    ).stdout()
  }

  @func()
  async verify(@argument({ ignore: SOURCE_IGNORE }) source: Directory, tests: boolean = true, runId: string = '', cargoJobs: number = -1, laneConcurrency: number = -1, reportAll: boolean = false, macosSdk?: Directory, lanePackage: string = '', laneTests: string = ''): Promise<string> {
    const lane = this.laneGate(tests, lanePackage, laneTests)
    const gate = async (): Promise<string> => {
      await this.fetchCargoRegistry(source)
      return this.verifyBody(source, tests, runId, cargoJobs, laneConcurrency, reportAll, macosSdk, lane)
    }
    return lane === undefined ? gate() : this.withinLaneBudget(gate())
  }

  private laneGate(tests: boolean, packageName: string, laneTests: string): LaneGate | undefined {
    if (packageName.length === 0 && laneTests.length === 0) return undefined
    if (tests) throw new Error('lane gate runs with --tests=false')
    const testTargets = laneTests.split(/[\s,]+/).filter(target => target.length > 0)
    if (testTargets.length === 0) throw new Error('lane gate needs LANE_TESTS')
    if (!PACKAGE_NAME_PATTERN.test(packageName)) throw new Error('LANE_PACKAGE must be a package name')
    for (const target of testTargets) {
      if (!LANE_TEST_TARGET_PATTERN.test(target)) throw new Error(`LANE_TESTS entry is not a test target: ${target}`)
      if (ROOT_ONLY_TESTS.some(test => test.package === packageName && test.target === target)) throw new Error(`LANE_TESTS entry needs the root-only runner: ${target}`)
    }
    return { packageName, testTargets }
  }

  private async withinLaneBudget(gate: Promise<string>): Promise<string> {
    let timer: ReturnType<typeof setTimeout> | undefined
    const expired = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(LANE_GATE_BUDGET_EXCEEDED)), LANE_GATE_BUDGET_MS)
    })
    try {
      return await Promise.race([gate, expired])
    } finally {
      clearTimeout(timer)
    }
  }

  private repositoryScopeAudit(clippied: Container): Container {
    return this.rustTestContainer(clippied)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', SCOPE_AUDIT_PACKAGE, '--test', SCOPE_AUDIT_TEST_TARGET, '--no-fail-fast', '--', SCOPE_AUDIT_FILTER])
  }

  private laneGateSteps(clippied: Container, lane: LaneGate): Container {
    let steps = this.withStructuralHelper(this.rustTestContainer(clippied))
    for (const target of lane.testTargets) {
      steps = steps.withExec(this.packageTestInvocation(lane.packageName, target).command)
    }
    return steps
  }

  private async verifyBody(source: Directory, tests: boolean = true, runId: string = '', cargoJobs: number = -1, laneConcurrency: number = -1, reportAll: boolean = false, macosSdk?: Directory, lane?: LaneGate): Promise<string> {
    const capacity = await this.engineCapacity(source, runId)
    const baseLaneNames = tests
      ? VERIFY_LANE_NAMES
      : FAST_VERIFY_LANE_NAMES
    const laneNames: ReadonlyArray<(typeof VERIFY_LANE_NAMES)[number] | typeof PRODUCTION_CHECK_LANE | 'macosClippy'> = macosSdk === undefined
      ? baseLaneNames
      : [...baseLaneNames, 'macosClippy']
    const skippedMacosClippy = macosSdk === undefined ? '\n\n[macosClippy] SKIPPED\nno macOS SDK' : ''
    const sizing = sizeGate(capacity, cargoJobs, laneConcurrency, laneNames, CARGO_LANE_NAMES)
    const sizingReport = `ci_gate_sizing cpu_count=${capacity.cpu_count} memory_bytes=${capacity.memory_bytes} cargo_jobs=${sizing.cargoJobs} lane_concurrency=${sizing.laneConcurrency}`
    let rust = this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs, CARGO_SHARDED_TEST_VOLUME)), runId)
      .withExec(['python3', RESOURCE_OBSERVATION_PATH, '--cargo-jobs', String(sizing.cargoJobs), '--lane-concurrency', String(sizing.laneConcurrency)])
    if (lane !== undefined) {
      rust = rust.withExec([...LANE_TARGETS, lane.packageName, ...lane.testTargets])
    }
    rust = rust
      .withExec(['cargo', 'fmt', '--all', '--', '--check'])
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '--workspace', '--all-targets', '--keep-going', '--', '-D', 'warnings'])
    let acceptanceBase: Container | undefined
    let repositoryLeaseRust: Container | undefined
    let rustTestShards: Container | undefined

    if (tests) {
      acceptanceBase = rust
      rust = rust.withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', RUST_TEST_MANIFEST, 'workspace', JSON.stringify(ROOT_ONLY_TESTS)])
      repositoryLeaseRust = rust.withExec(['python3', SHARDED_CARGO_TESTS, 'prepare', LEASE_TEST_MANIFEST, 'lease'])
      repositoryLeaseRust = this.rustTestContainer(repositoryLeaseRust)
      rust = rust.withExec(['python3', SHARDED_CARGO_TESTS, 'run-root', RUST_TEST_MANIFEST])
      rust = this.rustTestContainer(rust)
        .withExec([...LANE_POPULATION, 'consolidated'])
      rustTestShards = rust
    }
    const workspaceRust = (): Container => tests
      ? rust.withExec([...CARGO_SNAPSHOT, 'test', '--locked', '--workspace', '--doc', '--no-fail-fast', '--', ...ROOT_ONLY_SKIP_ARGS])
        .withDirectory('/src/tools/e2e/tests', source.directory('tools/e2e/tests'))
        .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', CLI_PACKAGE, '--bin', CLI_BINARY])
        .withExec(['install', '-D', `${CARGO_TARGET_PATH}/debug/${CLI_BINARY}`, `/e2e-output/${CLI_BINARY}`])
        .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', 'gitvane-daemon', '--bin', 'gitvane-daemon'])
        .withExec(['install', '-D', `${CARGO_TARGET_PATH}/debug/gitvane-daemon`, '/e2e-output/gitvane-daemon'])
        .withEnvVariable('GITVANE_GV_BIN', `/e2e-output/${CLI_BINARY}`)
        .withEnvVariable('GITVANE_DAEMON_BIN', '/e2e-output/gitvane-daemon')
        .withExec(['python3', '-c', "import unittest; suite = unittest.defaultTestLoader.discover('tools/e2e/tests', pattern='test_gv_*_differential.py'); assert suite.countTestCases() >= 2, 'missing gv differential tests'; result = unittest.TextTestRunner(verbosity=2).run(suite); raise SystemExit(not result.wasSuccessful() or bool(result.skipped))"])
      : lane === undefined ? this.repositoryScopeAudit(rust) : this.laneGateSteps(rust, lane)
    const runRust = async (): Promise<string> => {
      const preparedShards = rustTestShards
      const acceptance = acceptanceBase
      const cargoRealRunId = runId.length === 0 ? 'full-verify' : `full-verify-${runId}`
      return verifyLanes([
        ...(preparedShards === undefined ? [] : [{ name: 'shards', run: () => this.runPreparedTestShards(preparedShards, RUST_TEST_MANIFEST, RUST_TEST_SHARDS, sizing.cargoJobs) }]),
        { name: 'workspace', run: () => workspaceRust().stdout() },
        ...(acceptance === undefined ? [] : [{ name: 'guestPins', run: async () => {
          const releaseJobs = await this.probedReleaseCargoJobs(source)
          return acceptance
            .withEnvVariable(DEV_GUEST_IMAGE_PINS_VARIABLE, '/src/crates/workspace-runtime/tests/fixtures/dev_guest_image_pins.txt')
            .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'workspace-runtime', '--test', 'workspace_runtime_integration', '--', 'guest_layers::debug_override_embeds_and_fetches_dev_pins', '--exact', '--ignored'])
            .withEnvVariable('CARGO_BUILD_JOBS', String(releaseJobs))
            .withEnvVariable(DEV_GUEST_IMAGE_PINS_VARIABLE, '/src/crates/workspace-runtime/tests/fixtures/missing-dev-pins.txt')
            .withEnvVariable(GUEST_PINS_RELEASE_LTO_VARIABLE, GUEST_PINS_RELEASE_LTO)
            .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '--release', '-p', 'workspace-runtime', '--test', 'workspace_runtime_integration', '--', 'guest_layers::release_build_ignores_invalid_dev_override', '--exact', '--ignored'])
            .stdout()
        } }]),
        ...(tests ? [{ name: 'mcp', run: () => workspaceRust().withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'ngg', '--features', 'mcp-bridge', '--test', 'ngg_integration', '--', 'mcp_authentication::']).stdout() }] : []),
        ...(acceptance === undefined ? [] : [{ name: 'acceptance', run: () => acceptance.withEnvVariable('CARGO_BUILD_JOBS', CARGO_REAL_ACCEPTANCE_JOBS).withEnvVariable('NGG_CARGO_REAL_ACCEPTANCE', '1').withEnvVariable('NGG_CARGO_REAL_RUN_ID', cargoRealRunId).withExec(['python3', CARGO_REAL_ACCEPTANCE]).stdout() }]),
      ], { maxConcurrent: 1, reportAll: true })
    }

    const ciToolTests = (): Promise<string> => this.withLaneRunId(this.withGnuGateLinker(this.rustToolchainContainer(source, sizing.cargoJobs)), runId)
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'python3-yaml'])
      .withExec(['python3', PARALLEL_UNITTEST, 'run', '--start', CI_TOOL_TESTS, '--jobs', String(sizing.cargoJobs)])
      .stdout()
    const rustSubLanes = [
      { name: 'ciToolTests', run: ciToolTests },
      { name: 'cargo', run: runRust },
    ]

    const laneRunners: Record<(typeof VERIFY_LANE_NAMES)[number], () => Promise<string>> = {
      rust: () => verifyLanes(rustSubLanes, { maxConcurrent: rustSubLanes.length, reportAll: true }),
      muslClippy: () => this.muslClippyBody(source, runId, sizing.cargoJobs),
      muslDaemonTests: () => this.muslDaemonTestsBody(source, runId, sizing.cargoJobs),
      gitCredentialAttributes: () => this.gitCredentialAttributesBody(source, runId, sizing.cargoJobs),
      typecheck: () => this.typecheckBody(source, runId, sizing.cargoJobs),
      eslint: () => this.eslint(source, runId),
      vitest: () => this.vitestBody(source, runId, sizing.cargoJobs),
      agentqTests: () => this.agentqTests(source, runId),
      youtrackTests: () => this.youtrackTests(source, runId),
      hookTests: () => this.hookTests(source, runId),
      agentqWeb: () => this.agentqWeb(source, runId),
      tauriMcp: () => this.tauriMcpTests(source, runId),
      tauriWdio: () => this.tauriWdioBody(source, runId, sizing.cargoJobs),
      ciTests: () => this.ciTests(source, runId),
      licenseAudit: () => this.licenseAuditBody(source, runId, sizing.cargoJobs),
      ipcBindings: () => this.checkedGeneratedTypes(source, sizing.cargoJobs).stdout(),
      repositoryLeaseTests: () => this.verifyRepositoryLeaseTests(source, runId, sizing.cargoJobs, repositoryLeaseRust),
    }
    const macosClippyRunner = macosSdk === undefined
      ? undefined
      : () => this.macosClippy(source, macosSdk, runId, sizing.cargoJobs)
    const productionCheckRunner = () => this.productionCheck(source, runId, sizing.cargoJobs)
    const lanes = laneNames.map(name => ({ name, run: async () => {
      const started = Date.now()
      try {
        const runner = name === PRODUCTION_CHECK_LANE ? productionCheckRunner : name === 'macosClippy' ? macosClippyRunner : laneRunners[name]
        if (runner === undefined) throw new Error('macOS Clippy requires a macOS SDK')
        const output = await runner()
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

    try {
      return `${sizingReport}\n${await verifyLanes(lanes, { maxConcurrent: sizing.laneConcurrency, reportAll })}${skippedMacosClippy}`
    } catch (error) {
      if (error instanceof Error) {
        error.message = `${sizingReport}\n${error.message}${skippedMacosClippy}`
        throw error
      }
      throw new Error(`${sizingReport}${skippedMacosClippy}`, { cause: error })
    }
  }

  @func()
  async licenseAudit(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.licenseAuditBody(source, runId, cargoJobs)
  }

  @func()
  async licenseNotices(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<File> {
    await this.fetchCargoRegistry(source)
    return (await this.licenseNoticesContainer(source, runId, cargoJobs, ['--write'])).file('/src/THIRD_PARTY_NOTICES.txt')
  }

  private async licenseAuditBody(source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    return (await this.licenseNoticesContainer(source, runId, cargoJobs, [])).stdout()
  }

  private async licenseNoticesContainer(source: Directory, runId: string, cargoJobs: number, inventoryFlags: string[]): Promise<Container> {
    await dag.container().from(RUST_IMAGE)
      .withMountedCache(CARGO_DENY_HOME_PATH, dag.cacheVolume(CARGO_DENY_HOME_VOLUME), { sharing: CacheSharingMode.Locked })
      .withEnvVariable('CARGO_HOME', CARGO_DENY_HOME_PATH)
      .withExec(['cargo', 'install', '--locked', '--version', CARGO_DENY_VERSION, 'cargo-deny'])
      .sync()
    const rust = this.withLaneRunId(this.rustToolchainContainer(source, await this.probedCargoJobs(source, cargoJobs)), runId)
      .withMountedCache(CARGO_DENY_HOME_PATH, dag.cacheVolume(CARGO_DENY_HOME_VOLUME), { sharing: CacheSharingMode.Locked })
      .withExec([`${CARGO_DENY_HOME_PATH}/bin/cargo-deny`, '--locked', '--all-features', 'check', 'licenses', 'bans'])
      .withExec(['sh', '-ec', `if ${CARGO_DENY_HOME_PATH}/bin/cargo-deny --manifest-path /src/ci/tests/fixtures/gpl3/Cargo.toml check --config /src/deny.toml licenses > /tmp/gpl3-deny.log 2>&1; then echo 'GPL-3.0-only fixture was accepted' >&2; exit 1; fi; grep -q GPL-3.0-only /tmp/gpl3-deny.log || { cat /tmp/gpl3-deny.log >&2; exit 1; }`])
      .withExec(['sh', '-ec', 'cargo metadata --locked --format-version=1 --all-features > /tmp/cargo-license-metadata.json'])
    const npm = this.withLaneRunId(dag.container().from(YOUTRACK_IMAGE)
      .withWorkdir('/src')
      .withFile('/src/pnpm-lock.yaml', source.file('pnpm-lock.yaml'))
      .withFile('/src/tools/ci/npm_license_gate.py', source.file('tools/ci/npm_license_gate.py')), runId)
      .withExec(['python3', 'tools/ci/npm_license_gate.py', 'pnpm-lock.yaml', '/tmp/npm-license-audit.json'])
    return this.withLaneRunId(dag.container().from(YOUTRACK_IMAGE), runId)
      .withWorkdir('/src')
      .withFile('/src/Cargo.lock', source.file('Cargo.lock'))
      .withFile('/src/THIRD_PARTY_NOTICES.txt', source.file('THIRD_PARTY_NOTICES.txt'))
      .withFile('/src/tools/ci/license_inventory.py', source.file('tools/ci/license_inventory.py'))
      .withFile('/tmp/cargo-license-metadata.json', rust.file('/tmp/cargo-license-metadata.json'))
      .withFile('/tmp/npm-license-audit.json', npm.file('/tmp/npm-license-audit.json'))
      .withExec(['python3', 'tools/ci/license_inventory.py', 'Cargo.lock', '/tmp/cargo-license-metadata.json', '/tmp/npm-license-audit.json', 'THIRD_PARTY_NOTICES.txt', ...inventoryFlags])
  }

  @func()
  async vitest(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.vitestBody(source, runId, cargoJobs)
  }

  private async vitestBody(source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    return this.withLaneRunId(this.frontendContainer(source, await this.probedCargoJobs(source, cargoJobs)), runId)
      .withDirectory('/src', dag.directory().withDirectory('/', source, { include: FRONTEND_TEST_SOURCE }))
      .withFile(`/src/${VITEST_FAILURE_SUMMARY}`, source.file(VITEST_FAILURE_SUMMARY))
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['sh', '-c', `pnpm test --maxWorkers=${VITEST_GATE_WORKERS} --minWorkers=${VITEST_GATE_WORKERS} --reporter=default --reporter=json --outputFile=${VITEST_FAILURE_REPORT} >${VITEST_OUTPUT_LOG} 2>&1; vitest_status=$?; node ${VITEST_FAILURE_SUMMARY} ${VITEST_FAILURE_REPORT}; summary_status=$?; if [ "$summary_status" -ne 0 ]; then tail -n ${VITEST_OUTPUT_TAIL_LINES} ${VITEST_OUTPUT_LOG}; exit "$summary_status"; fi; exit "$vitest_status"`])
      .stdout()
  }

  @func()
  async typecheck(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.typecheckBody(source, runId, cargoJobs)
  }

  private async typecheckBody(source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    return this.withLaneRunId(this.frontendContainer(source, await this.probedCargoJobs(source, cargoJobs)), runId)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'typecheck'])
      .withExec(['pnpm', 'exec', 'vite', 'build'])
      .stdout()
  }

  @func()
  async eslint(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.nodeContainer(dag.directory().withDirectory('/', source, { include: ESLINT_INSTALL_SOURCE })), runId)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withDirectory('/src', dag.directory().withDirectory('/', source, { include: ESLINT_SOURCE, exclude: ESLINT_SOURCE_IGNORE }))
      .withExec(['pnpm', 'lint'])
      .stdout()
  }

  @func()
  async generateTypes(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.generateTypesBody(source)
  }

  private async generateTypesBody(source: Directory): Promise<Directory> {
    return this.rawGeneratedTypes(source, await this.probedCargoJobs(source)).directory(GENERATED_TYPES_PATH)
  }

  @func()
  async checkIpcBindings(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.checkIpcBindingsBody(source)
  }

  private async checkIpcBindingsBody(source: Directory): Promise<string> {
    return this.checkedGeneratedTypes(source, await this.probedCargoJobs(source)).stdout()
  }

  @func()
  async ipcBindingsContract(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    baselineBindings: File,
    baselineCommit: string,
    rebaselineTicket: string = '',
  ): Promise<File> {
    await this.fetchCargoRegistry(source)
    return this.ipcBindingsContractBody(source, baselineBindings, baselineCommit, rebaselineTicket)
  }

  private async ipcBindingsContractBody(
    source: Directory,
    baselineBindings: File,
    baselineCommit: string,
    rebaselineTicket: string = '',
  ): Promise<File> {
    if (!/^[0-9a-f]{40}$/.test(baselineCommit)) {
      throw new Error('baseline commit metadata must be a 40-character lowercase Git commit ID')
    }
    if (rebaselineTicket.length > 0 && !IPC_REBASELINE_TICKET.test(rebaselineTicket)) {
      throw new Error('rebaseline ticket must name a YouTrack issue such as NGG-323')
    }
    return this.rawGeneratedTypes(source, await this.probedCargoJobs(source))
      .withFile(IPC_BASELINE_BINDINGS_PATH, baselineBindings)
      .withExec([
        'python3',
        IPC_BINDINGS_CONTRACT_TOOL,
        'capture',
        '--bindings',
        GENERATED_BINDINGS_PATH,
        '--baseline-bindings',
        IPC_BASELINE_BINDINGS_PATH,
        '--baseline-commit',
        baselineCommit,
        '--rebaseline-ticket',
        rebaselineTicket,
        '--output',
        IPC_BINDINGS_CONTRACT_OUTPUT,
      ])
      .file(IPC_BINDINGS_CONTRACT_OUTPUT)
  }

  @func()
  async cliBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, macosSdk: Directory, buildCommit: string = ''): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.cliBuildBody(source, macosSdk, buildCommit)
  }

  private async cliBuildBody(source: Directory, macosSdk: Directory, buildCommit: string): Promise<Directory> {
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
      .withEnvVariable('MACOSX_DEPLOYMENT_TARGET', '11.0')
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
      .withExec(['cargo', 'zigbuild', '--locked', '-p', CLI_PACKAGE, '--bin', CLI_BINARY, '--features', 'macos-cross', '--target', CLI_MACOS_TARGET])
      .withExec(['cargo', 'zigbuild', '--locked', '-p', 'git-engine', '--bin', TAURI_STRUCTURAL_HELPER, '--target', CLI_MACOS_TARGET])
      .withExec(['sh', '-ec', `file target/${CLI_MACOS_TARGET}/debug/${CLI_BINARY} | grep -E 'Mach-O 64-bit (arm64|aarch64) executable'`])
      .withExec(['sh', '-ec', `file target/${CLI_MACOS_TARGET}/debug/${TAURI_STRUCTURAL_HELPER} | grep -E 'Mach-O 64-bit (arm64|aarch64) executable'`])
      .withExec(['install', '-D', `target/${CLI_MACOS_TARGET}/debug/${CLI_BINARY}`, `/cli-output/${CLI_BINARY}`])
      .withExec(['install', '-D', `target/${CLI_MACOS_TARGET}/debug/${TAURI_STRUCTURAL_HELPER}`, `/cli-output/${TAURI_STRUCTURAL_HELPER}`])
    return builder.directory('/cli-output')
  }

  @func()
  async daemonMacosBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, macosSdk: Directory, devGuestPins?: File): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.daemonMacosBuildBody(source, macosSdk, devGuestPins)
  }

  private async daemonMacosBuildBody(source: Directory, macosSdk: Directory, devGuestPins?: File): Promise<Directory> {
    const cargoJobs = await this.probedReleaseCargoJobs(source)
    const profile = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_PROFILE
    const output = devGuestPins === undefined ? DAEMON_RELEASE_PROFILE : DAEMON_DEV_OUTPUT
    const base = dag.container().from(RUST_IMAGE)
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
    const builder = (devGuestPins === undefined ? base : base
      .withMountedFile(DAEMON_DEV_GUEST_PINS_PATH, devGuestPins)
      .withEnvVariable(DEV_GUEST_IMAGE_PINS_VARIABLE, DAEMON_DEV_GUEST_PINS_PATH)
      .with(container => DAEMON_DEV_PROFILE_OVERRIDES.reduce((current, [name, value]) => current.withEnvVariable(name, value), container)))
      .withExec(['cargo', 'zigbuild', '--locked', '--profile', profile, '-p', DAEMON_PACKAGE, '--bin', DAEMON_BINARY, '--target', DAEMON_MACOS_TARGET])
      .withExec(['sh', '-ec', `file target/${DAEMON_MACOS_TARGET}/${output}/${DAEMON_BINARY} | grep -E 'Mach-O 64-bit (arm64|aarch64) executable'`])
      .withExec(['cargo', 'build', '--locked', '--profile', profile, '-p', DAEMON_PACKAGE, '--bin', DAEMON_BINARY, '--bin', 'verify_daemon_bundle'])
      .withExec(['install', '-D', `target/${DAEMON_MACOS_TARGET}/${output}/${DAEMON_BINARY}`, `${DAEMON_MACOS_OUTPUT}/${DAEMON_BINARY}`])
      .withExec(['python3', '/src/tools/ci/daemon_bundle.py', DAEMON_MACOS_OUTPUT, DAEMON_MACOS_TARGET, '/src/Cargo.toml', `target/${output}/verify_daemon_bundle`, `target/${output}/${DAEMON_BINARY}`])
    return builder.directory(DAEMON_MACOS_OUTPUT)
  }


  @func()
  async cliBuildLinux(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, buildCommit: string = ''): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.cliBuildLinuxBody(source, target, buildCommit)
  }

  private async cliBuildLinuxBody(source: Directory, target: string, buildCommit: string): Promise<Directory> {
    const architecture = CLI_LINUX_ARCHITECTURES[target]
    if (architecture === undefined) throw new Error(CLI_LINUX_TARGET_UNSUPPORTED)
    if (target === MUSL_TARGET_X86_64 || target === MUSL_TARGET_AARCH64) {
      const nativeTarget = await this.nativeMuslTarget()
      const cross = target !== nativeTarget
      const container = this.muslContainer(source, nativeTarget, `${CARGO_CLI_BUILD_VOLUME_PREFIX}-${nativeTarget}-${target}`, await this.probedCargoJobs(source))
        .withExec(['apk', 'add', '--no-cache', 'file'])
      const builder = (cross ? this.muslCrossContainer(container, nativeTarget, target) : container)
        .with(withBuildCommit(buildCommit))
        .withExec([...CARGO_SNAPSHOT, cross ? 'zigbuild' : 'build', '--locked', '-p', CLI_PACKAGE, '-p', 'git-engine', '--bins', '--target', target, ...(cross ? ['--features', CLI_MUSL_CROSS_FEATURE] : [])])
        .withExec(['sh', '-ec', `file target/${target}/debug/${CLI_BINARY} | grep -E 'ELF 64-bit LSB [^,]*executable, ${architecture}.*${CLI_MUSL_STATIC_LINK}'`])
        .withExec(['sh', '-ec', `file target/${target}/debug/${TAURI_STRUCTURAL_HELPER} | grep -E 'ELF 64-bit LSB [^,]*executable, ${architecture}.*${CLI_MUSL_STATIC_LINK}'`])
        .withExec(['install', '-D', `target/${target}/debug/${CLI_BINARY}`, `/cli-output/${CLI_BINARY}`])
        .withExec(['install', '-D', `target/${target}/debug/${TAURI_STRUCTURAL_HELPER}`, `/cli-output/${TAURI_STRUCTURAL_HELPER}`])
      const runtime = dag.container({ platform: this.muslPlatform(target) })
        .from(MUSL_RUNTIME_IMAGE)
        .withFile(`/bundle/${CLI_BINARY}`, builder.file(`/cli-output/${CLI_BINARY}`))
        .withExec([`/bundle/${CLI_BINARY}`, '--version'])
      await runtime.stdout()
      return builder.directory('/cli-output')
    }
    const builder = this.rustToolchainContainer(source, await this.probedCargoJobs(source), `${CARGO_CLI_BUILD_VOLUME_PREFIX}-${target}`)
      .with(withBuildCommit(buildCommit))
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'file'])
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${target}' || { echo 'Requested gv target must match the engine native Rust host' >&2; exit 1; }`])
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', CLI_PACKAGE, '--bin', CLI_BINARY, '--target', target])
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', 'git-engine', '--bin', TAURI_STRUCTURAL_HELPER, '--target', target])
      .withExec(['sh', '-ec', `file target/${target}/debug/${CLI_BINARY} | grep -E 'ELF 64-bit LSB [^,]*executable, ${architecture}'`])
      .withExec(['sh', '-ec', `file target/${target}/debug/${TAURI_STRUCTURAL_HELPER} | grep -E 'ELF 64-bit LSB [^,]*executable, ${architecture}'`])
      .withExec(['install', '-D', `target/${target}/debug/${CLI_BINARY}`, `/cli-output/${CLI_BINARY}`])
      .withExec(['install', '-D', `target/${target}/debug/${TAURI_STRUCTURAL_HELPER}`, `/cli-output/${TAURI_STRUCTURAL_HELPER}`])
    return builder.directory('/cli-output')
  }

  @func()
  async tauriWdio(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    await this.fetchCargoRegistry(source)
    return this.tauriWdioBody(source, runId, cargoJobs)
  }

  private async tauriWdioBody(source: Directory, runId: string = '', cargoJobs: number = -1): Promise<string> {
    const target = await this.nativeLinuxTauriTarget(source)
    const builder = this.linuxTauriBuilder(source, target, await this.probedCargoJobs(source, cargoJobs),
      'debug', ['deb'], ['--debug', '--features', 'wdio-webdriver'])
      .withExec(['sh', '-ec', [
        `mkdir -p ${TAURI_BUNDLE_OUTPUT}`,
        `set -- ${CARGO_TARGET_PATH}/${target}/debug/bundle/deb/*.deb; test "$#" -eq 1 && test -f "$1"; install -m 0644 "$1" ${TAURI_BUNDLE_OUTPUT}/`,
      ].join('\n')])
    return this.withLaneRunId(dag.container().from(NODE_IMAGE), runId)
      .withDirectory('/bundle', builder.directory(TAURI_BUNDLE_OUTPUT))
      .withDirectory('/src/tools/tauri-wdio', source.directory('tools/tauri-wdio'))
      .withFile('/src/tools/ci/check_desktop_binaries.py', source.file('tools/ci/check_desktop_binaries.py'))
      .withWorkdir('/src/tools/tauri-wdio')
      .withExec(['apt-get', 'update'])
      .withExec(['sh', '-ec', `apt-get install -y --no-install-recommends ${TAURI_WDIO_PACKAGES.join(' ')} /bundle/*.deb`])
      .withExec(['npm', 'install', '--ignore-scripts', '--no-audit', '--no-fund'])
      .withEnvVariable('WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS', '1')
      .withEnvVariable('WEBKIT_DISABLE_COMPOSITING_MODE', '1')
      .withEnvVariable(TAURI_E2E_PROFILE_ENV, TAURI_E2E_PROFILE_ENABLED)
      .withExec(['node', '--test', 'guest-session.test.mjs'])
      .withExec(['sh', '-ec', `package=$(dpkg-deb -f /bundle/*.deb Package); dpkg -L "$package" | python3 /src/tools/ci/check_desktop_binaries.py /usr/bin/ngg /usr/bin/${TAURI_STRUCTURAL_HELPER}; export GITVANE_E2E_APP_BINARY=/usr/bin/ngg; dbus-run-session -- xvfb-run -a node run.mjs 2>&1`])
      .stdout()
  }

  @func()
  async tauriBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, qaMcp: boolean = false): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.tauriBuildBody(source, target, qaMcp)
  }

  private async tauriBuildBody(source: Directory, target: string, qaMcp: boolean = false): Promise<Directory> {
    this.requireLinuxTauriTarget(target)
    const cargoJobs = await (qaMcp ? this.probedCargoJobs(source) : this.probedReleaseCargoJobs(source))
    const flags = qaMcp ? ['--debug', '--features', 'mcp-bridge', '--config', 'src-tauri/tauri.mcp.conf.json'] : []
    const profile = qaMcp ? 'debug' : 'release'
    const builder = this.linuxTauriBuilder(source, target, cargoJobs, profile, [], flags)
      .withExec(['install', '-D', `/src/target/${target}/${profile}/ngg`, '/tauri-output/ngg'])
      .withExec(['install', '-D', '-m', '0755', `${TAURI_STRUCTURAL_HELPER_BUNDLE}-${target}`, `/tauri-output/${TAURI_STRUCTURAL_HELPER}`])
    return dag.directory()
      .withFile('ngg', builder.file('/tauri-output/ngg'))
      .withFile(TAURI_STRUCTURAL_HELPER, builder.file(`/tauri-output/${TAURI_STRUCTURAL_HELPER}`))
  }

  @func()
  async tauriLinuxBundle(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, sourceRevision: string): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.tauriLinuxBundleBody(source, target, sourceRevision)
  }

  private async tauriLinuxBundleBody(source: Directory, target: string, sourceRevision: string): Promise<Directory> {
    this.requireLinuxTauriTarget(target)
    this.requireSourceRevision(sourceRevision)
    const sidecarArch = TAURI_LINUX_SIDECAR_ARCH[target]
    if (sidecarArch === undefined) throw new Error(TAURI_LINUX_TARGET_UNSUPPORTED)
    const sidecars = await sidecarBundle(source, sidecarArch)
    const daemonArtifacts = new Map<string, Directory>()
    for (const daemonTarget of DAEMON_LINUX_TARGETS) {
      daemonArtifacts.set(daemonTarget, await this.daemonBuildBody(source, daemonTarget))
    }
    const cargoJobs = await this.probedReleaseCargoJobs(source)
    const bundles = `${CARGO_TARGET_PATH}/${target}/release/bundle`
    const builder = this.linuxTauriBuilder(source, target, cargoJobs, 'release', [TAURI_LINUX_BUNDLES], [], sidecars, daemonArtifacts)
      .withExec(['sh', '-ec', [
        `mkdir -p ${TAURI_BUNDLE_OUTPUT}`,
        `set -- ${bundles}/deb/*.deb; test "$#" -eq 1 && test -f "$1"; install -m 0644 "$1" ${TAURI_BUNDLE_OUTPUT}/`,
        `set -- ${bundles}/appimage/*.AppImage; test "$#" -eq 1 && test -f "$1"; install -m 0755 "$1" ${TAURI_BUNDLE_OUTPUT}/`,
        `cd ${TAURI_BUNDLE_OUTPUT} && sha256sum -- *.deb *.AppImage > SHA256SUMS`,
      ].join('\n')])
    const smoke = [
      'dbus-run-session', '--', 'xvfb-run', '-a',
      'python3', '/smoke/desktop_smoke.py', '--config', '/smoke/tauri.conf.json',
      '--expect-daemon-artifacts', String(DAEMON_LINUX_TARGETS.length), '--',
    ].join(' ')
    const policy = dag.container()
      .from('ubuntu:24.04')
      .withDirectory('/bundle', builder.directory(TAURI_BUNDLE_OUTPUT))
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'apparmor'])
      .withExec(['sh', '-ec', 'mkdir -p /tmp/gitvane-policy && dpkg-deb --extract /bundle/*.deb /tmp/gitvane-policy && apparmor_parser -Q -K /tmp/gitvane-policy/etc/apparmor.d/gitvane'])
    await policy.sync()
    const runtime = dag.container()
      .from(TAURI_SMOKE_IMAGE)
      .withDirectory('/bundle', builder.directory(TAURI_BUNDLE_OUTPUT))
      .withFile('/smoke/desktop_smoke.py', source.file(DESKTOP_SMOKE))
      .withFile('/smoke/tauri.conf.json', source.file(TAURI_CONFIG))
      .withFile('/src/tools/ci/check_desktop_binaries.py', source.file('tools/ci/check_desktop_binaries.py'))
      .withFile('/src/tools/ci/check_bundle_notices.py', source.file(BUNDLE_NOTICES_CHECK))
      .withFile('/src/tools/ci/check_sidecar_bundle.py', source.file(SIDECAR_BUNDLE_CHECK))
      .withFile('/src/tools/ci/check_daemon_bundle_contents.py', source.file('tools/ci/check_daemon_bundle_contents.py'))
      .withFile('/expected/LICENSE', source.file('LICENSE'))
      .withFile('/expected/NOTICE', source.file('NOTICE'))
      .withFile('/expected/THIRD_PARTY_NOTICES.txt', source.file('THIRD_PARTY_NOTICES.txt'))
      .withFile('/expected/LIBGIT2_COPYING', source.file('vendor/libgit2-sys/libgit2/COPYING'))
      .withExec(['apt-get', 'update'])
      .withExec(['sh', '-ec', `apt-get install -y --no-install-recommends ${TAURI_SMOKE_PACKAGES.join(' ')} /bundle/*.deb`])
      .withEnvVariable('WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS', '1')
      .withEnvVariable('WEBKIT_DISABLE_COMPOSITING_MODE', '1')
      .withEnvVariable('APPIMAGE_EXTRACT_AND_RUN', '1')
      .withExec(['sh', '-ec', `cd /bundle && sha256sum -c SHA256SUMS`])
      .withExec(['sh', '-ec', `package=$(dpkg-deb -f /bundle/*.deb Package); dpkg -L "$package" | python3 /src/tools/ci/check_desktop_binaries.py /usr/bin/ngg /usr/bin/${TAURI_STRUCTURAL_HELPER} /usr/bin/${CLI_BINARY} /usr/bin/cloud-hypervisor /usr/bin/virtiofsd; ${smoke} /usr/bin/ngg`])
      .withExec(['sh', '-ec', `mkdir -p /tmp/gitvane-deb && dpkg-deb --extract /bundle/*.deb /tmp/gitvane-deb && python3 /src/tools/ci/check_sidecar_bundle.py /tmp/gitvane-deb ${sidecarArch}`])
      .withExec(['sh', '-ec', 'package=$(dpkg-deb -f /bundle/*.deb Package); dpkg -L "$package" | python3 /src/tools/ci/check_daemon_bundle_contents.py'])
      .withExec(['sh', '-ec', 'package=$(dpkg-deb -f /bundle/*.deb Package); python3 /src/tools/ci/check_bundle_notices.py /expected --package "$package"'])
      .withExec(['sh', '-ec', `${smoke} /bundle/*.AppImage`])
      .withExec(['sh', '-ec', 'cd /tmp && /bundle/*.AppImage --appimage-extract > /dev/null && python3 /src/tools/ci/check_bundle_notices.py /expected --directory /tmp/squashfs-root'])
      .withExec(['python3', '/src/tools/ci/check_sidecar_bundle.py', '/tmp/squashfs-root', sidecarArch])
      .withExec(['sh', '-ec', 'find /tmp/squashfs-root -type f | python3 /src/tools/ci/check_daemon_bundle_contents.py --root /tmp/squashfs-root'])
    await runtime.sync()
    return runtime.directory('/bundle').withNewFile(TAURI_MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
  }

  private async nativeLinuxTauriTarget(source: Directory): Promise<string> {
    const version = await this.withInstalledToolchain(dag.container().from(RUST_IMAGE), source)
      .withExec(['rustc', '-vV']).stdout()
    const host = version.split('\n').find(line => line.startsWith(RUST_HOST_PREFIX))
    if (host === undefined) throw new Error(RUST_HOST_UNKNOWN)
    const target = host.slice(RUST_HOST_PREFIX.length).trim()
    this.requireLinuxTauriTarget(target)
    return target
  }

  private requireLinuxTauriTarget(target: string): void {
    if (!TAURI_LINUX_TARGETS.includes(target)) throw new Error(TAURI_LINUX_TARGET_UNSUPPORTED)
  }

  private requireSourceRevision(sourceRevision: string): void {
    if (!SOURCE_REVISION_PATTERN.test(sourceRevision)) throw new Error(SOURCE_REVISION_INVALID)
  }

  private linuxTauriBuilder(source: Directory, target: string, cargoJobs: number, profile: string, bundles: string[], flags: string[], sidecars?: Directory, daemonArtifacts?: Map<string, Directory>): Container {
    const frontend = this.frontendContainer(source, cargoJobs)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'build'])
    const overlay = JSON.stringify({ build: {
      beforeBuildCommand: '',
      runner: { cmd: '/src/tools/ci/tauri-cargo.sh', cwd: '/src' },
    } })
    const bundling = bundles.length === 0 ? ['--no-bundle'] : ['--bundles', ...bundles]
    const args = ['node', TAURI_CLI, 'build', ...bundling, '--target', target, ...flags,
      ...(sidecars === undefined ? [] : ['--config', 'src-tauri/tauri.linux.bundle.conf.json']),
      '--config', overlay, '--', '--locked', '--manifest-path', '/src/src-tauri/Cargo.toml']
    const cacheProfile = profile === 'debug' ? CARGO_DEBUG_MCP_PROFILE : CARGO_RELEASE_DEFAULT_PROFILE
    const cacheVolume = `${CARGO_NATIVE_BUILD_VOLUME_PREFIX}-${target}-${cacheProfile}`
    const builder = this.rustToolchainContainer(source, cargoJobs, cacheVolume)
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${target}' || { echo 'Requested Tauri target must match the engine native Rust host' >&2; exit 1; }`])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'file', 'xdg-utils', 'patchelf'])
      .withEnvVariable('APPIMAGE_EXTRACT_AND_RUN', '1')
      .withEnvVariable('NO_STRIP', 'true')
      .withEnvVariable('PATCHELF', TAURI_APPIMAGE_PATCHELF)
      .withEnvVariable(TAURI_APPIMAGE_APPDIR_VARIABLE, `${CARGO_TARGET_PATH}/${target}/${profile}/bundle/appimage/${TAURI_APPIMAGE_APPDIR}`)
      .withExec(['chmod', '+x', TAURI_APPIMAGE_PATCHELF])
      .withFile('/usr/local/bin/node', dag.container().from(NODE_IMAGE).file('/usr/local/bin/node'))
      .withMountedDirectory('/src/node_modules', frontend.directory('/src/node_modules'))
      .withMountedDirectory('/src/dist', frontend.directory('/src/dist'))
      .withExec(['python3', '/src/tools/ci/tauri_frontend_fingerprint.py'])
      .withExec(['chmod', '+x', '/src/tools/ci/tauri-cargo.sh'])
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', 'git-engine', '--bin', TAURI_STRUCTURAL_HELPER, '--target', target, ...(profile === 'release' ? ['--release'] : [])])
      .withExec(['install', '-D', '-m', '0755', `${CARGO_TARGET_PATH}/${target}/${profile}/${TAURI_STRUCTURAL_HELPER}`, `${TAURI_STRUCTURAL_HELPER_BUNDLE}-${target}`])
      .withExec(['rm', '-rf', `${CARGO_TARGET_PATH}/${target}/${profile}/bundle`])
    const packaged = sidecars === undefined ? builder : builder
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '-p', CLI_PACKAGE, '--bin', CLI_BINARY, '--target', target, ...(profile === 'release' ? ['--release'] : [])])
      .withExec(['install', '-D', '-m', '0755', `${CARGO_TARGET_PATH}/${target}/${profile}/${CLI_BINARY}`, `${TAURI_CLI_BUNDLE}-${target}`])
      .withFile(`/src/src-tauri/binaries/cloud-hypervisor-${target}`, sidecars.file('cloud-hypervisor'))
      .withFile(`/src/src-tauri/binaries/virtiofsd-${target}`, sidecars.file('virtiofsd'))
      .withFile('/src/src-tauri/resources/sidecar-manifest.json', sidecars.file('manifest.json'))
      .withDirectory('/src/src-tauri/resources/sidecars', sidecars)
    let resources = packaged
    if (daemonArtifacts !== undefined) {
      for (const [daemonTarget, bundle] of daemonArtifacts) {
        resources = resources.withDirectory(`/src/src-tauri/resources/daemon-bundles/${daemonTarget}`, bundle)
      }
    }
    return resources.withExec(args)
  }

  private macosCrossToolchain(source: Directory, macosSdk: Directory, cargoJobs: number, target: string): Container {
    return dag.container().from(RUST_IMAGE)
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'python3-venv', 'perl', 'make', 'pkg-config', 'cmake', 'file'])
      .withExec(['python3', '-m', 'venv', '/opt/zig'])
      .withExec(['/opt/zig/bin/pip', 'install', `ziglang==${CLI_ZIG_VERSION}`])
      .withFile(`${TOOLCHAIN_PATH}/${TOOLCHAIN_FILE}`, source.file(TOOLCHAIN_FILE))
      .withWorkdir(TOOLCHAIN_PATH)
      .withExec(['python3', '-c', `import subprocess, tomllib; config = tomllib.load(open('rust-toolchain.toml', 'rb'))['toolchain']; subprocess.run(['rustup', 'toolchain', 'install', config['channel'], '--profile', config['profile'], '--target', '${target}'], check=True)`])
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
  }

  @func()
  async tauriMacosExperimentalBuild(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    macosSdk: Directory,
    sourceRevision: string,
    qaMcp: boolean = false,
    target: string = TAURI_MACOS_EXPERIMENTAL_TARGET,
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.tauriMacosExperimentalBuildBody(source, macosSdk, sourceRevision, qaMcp, target)
  }

  private async tauriMacosExperimentalBuildBody(
    source: Directory,
    macosSdk: Directory,
    sourceRevision: string,
    qaMcp: boolean = false,
    target: string = TAURI_MACOS_EXPERIMENTAL_TARGET,
  ): Promise<Directory> {
    this.requireSourceRevision(sourceRevision)
    const architecture = TAURI_MACOS_ARCHITECTURES[target]
    if (architecture === undefined) throw new Error(TAURI_MACOS_TARGET_UNSUPPORTED)
    const cargoJobs = await (qaMcp ? this.probedCargoJobs(source) : this.probedReleaseCargoJobs(source))
    const frontend = this.frontendContainer(source, cargoJobs)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'build'])
    const overlay = JSON.stringify({ build: {
      beforeBuildCommand: '',
      runner: { cmd: '/src/tools/ci/tauri-zigbuild.sh', cwd: '/src' },
    } })
    const args = [
      'node', TAURI_CLI, 'build', '--no-bundle',
      '--target', target,
    ]
    if (qaMcp) args.push('--debug', '--features', 'mcp-bridge', '--config', 'src-tauri/tauri.mcp.conf.json')
    args.push('--config', overlay, '--', '--locked', '--manifest-path', '/src/src-tauri/Cargo.toml')
    const profile = qaMcp ? 'debug' : 'release'
    const container = this.macosCrossToolchain(source, macosSdk, cargoJobs, target)
      .withWorkdir('/src')
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: RUST_SOURCE }))
      .with(current => qaMcp ? current : withMacosReleaseProfile(current))
    const builder = this.withCargoTargetCache(container, `${CARGO_MACOS_BUILD_VOLUME_PREFIX}-${qaMcp ? CARGO_DEBUG_MCP_PROFILE : CARGO_RELEASE_DEFAULT_PROFILE}`)
      .withFile('/usr/local/bin/node', dag.container().from(NODE_IMAGE).file('/usr/local/bin/node'))
      .withMountedDirectory('/src/node_modules', frontend.directory('/src/node_modules'))
      .withMountedDirectory('/src/dist', frontend.directory('/src/dist'))
      .withExec(['python3', '/src/tools/ci/tauri_frontend_fingerprint.py'])
      .withExec(['chmod', '+x', '/src/tools/ci/tauri-zigbuild.sh'])
      .withExec(['cargo', 'zigbuild', '--locked', '-p', 'git-engine', '--bin', TAURI_STRUCTURAL_HELPER, '--target', target, ...(qaMcp ? [] : ['--release'])])
      .withExec(['sh', '-ec', `file target/${target}/${profile}/${TAURI_STRUCTURAL_HELPER} | grep -E 'Mach-O 64-bit ${architecture} executable'`])
      .withExec(['install', '-D', '-m', '0755', `${CARGO_TARGET_PATH}/${target}/${profile}/${TAURI_STRUCTURAL_HELPER}`, `${TAURI_STRUCTURAL_HELPER_BUNDLE}-${target}`])
      .withExec(args)
      .withExec(['sh', '-ec', `file target/${target}/${profile}/ngg | grep -E 'Mach-O 64-bit ${architecture} executable'`])
      .withExec(['install', '-D', `target/${target}/${profile}/ngg`, TAURI_MACOS_EXPERIMENTAL_OUTPUT])
      .withExec(['install', '-D', '-m', '0755', `${TAURI_STRUCTURAL_HELPER_BUNDLE}-${target}`, `/tauri-macos-experimental-output/${TAURI_STRUCTURAL_HELPER}`])
    return dag.directory()
      .withFile('ngg', builder.file(TAURI_MACOS_EXPERIMENTAL_OUTPUT))
      .withFile(TAURI_STRUCTURAL_HELPER, builder.file(`/tauri-macos-experimental-output/${TAURI_STRUCTURAL_HELPER}`))
      .withNewFile(TAURI_MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
  }

  @func()
  async tauriMacosBundle(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    macosSdk: Directory,
    target: string,
    sourceRevision: string,
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.tauriMacosBundleBody(source, macosSdk, target, sourceRevision)
  }

  private async tauriMacosBundleBody(
    source: Directory,
    macosSdk: Directory,
    target: string,
    sourceRevision: string,
  ): Promise<Directory> {
    const executable = await this.tauriMacosExperimentalBuildBody(source, macosSdk, sourceRevision, false, target)
    const daemonArtifact = await this.daemonMacosBuildBody(source, macosSdk)
    const assembler = dag.container()
      .from(YOUTRACK_IMAGE)
      .withFile('/app/ngg', executable.file('ngg'))
      .withFile(`/app/${TAURI_STRUCTURAL_HELPER}`, executable.file(TAURI_STRUCTURAL_HELPER))
      .withFile('/app/tauri.conf.json', source.file(TAURI_CONFIG))
      .withDirectory('/app/icons', source.directory(TAURI_ICONS))
      .withFile('/app/resources/LICENSE', source.file('LICENSE'))
      .withFile('/app/resources/NOTICE', source.file('NOTICE'))
      .withFile('/app/resources/THIRD_PARTY_NOTICES.txt', source.file('THIRD_PARTY_NOTICES.txt'))
      .withFile('/app/resources/LIBGIT2_COPYING', source.file('vendor/libgit2-sys/libgit2/COPYING'))
      .withDirectory(`/app/resources/daemon-bundles/${DAEMON_MACOS_TARGET}`, daemonArtifact)
      .withFile('/app/macos_app_bundle.py', source.file(MACOS_APP_BUNDLE))
      .withExec([
        'python3', '/app/macos_app_bundle.py',
        '--config', '/app/tauri.conf.json',
        '--executable', '/app/ngg',
        '--sidecar', `/app/${TAURI_STRUCTURAL_HELPER}`,
        '--icons', '/app/icons',
        '--resources', '/app/resources',
        '--minimum-system-version', MACOS_DEPLOYMENT_TARGET,
        '--output', TAURI_BUNDLE_OUTPUT,
      ])
    return assembler.directory(TAURI_BUNDLE_OUTPUT)
      .withFile(TAURI_MACOS_SOURCE_REVISION_FILE, executable.file(TAURI_MACOS_SOURCE_REVISION_FILE))
  }

  @func()
  async tauriMacosReleaseBundle(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    macosSdk: Directory,
    target: string,
    sourceRevision: string,
    certificate?: Secret,
    certificatePassword?: Secret,
    appStoreConnectApiKey?: Secret,
  ): Promise<Directory> {
    if (certificate !== undefined && certificatePassword === undefined) throw new Error('Apple certificate password is required')
    if (appStoreConnectApiKey !== undefined && certificate === undefined) throw new Error('Apple notarization requires a signing certificate')
    await this.fetchCargoRegistry(source)
    const bundle = await this.tauriMacosBundleBody(source, macosSdk, target, sourceRevision)
    const release = `apple-codesign-${MACOS_CODESIGN_VERSION}-aarch64-unknown-linux-musl`
    const url = `https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign%2F${MACOS_CODESIGN_VERSION}/${release}.tar.gz`
    const signer = dag.container().from(YOUTRACK_IMAGE)
      .withDirectory('/bundle', bundle)
      .withFile('/src/Cargo.toml', source.file('Cargo.toml'))
      .withFile('/src/src-tauri/entitlements.plist', source.file('src-tauri/entitlements.plist'))
      .withFile('/src/tools/ci/daemon_bundle.py', source.file('tools/ci/daemon_bundle.py'))
      .withFile('/src/tools/ci/macos_sign_package.sh', source.file('tools/ci/macos_sign_package.sh'))
      .withFile('/src/tools/ci/macos_validate_package.py', source.file('tools/ci/macos_validate_package.py'))
      .withFile('/src/tools/ci/macos_codesign.py', source.file('tools/ci/macos_codesign.py'))
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'ca-certificates', 'curl', 'openssl', 'zip'])
      .withExec(['sh', '-ec', `curl -fsSL '${url}' -o /tmp/rcodesign.tar.gz && echo '${MACOS_CODESIGN_SHA256}  /tmp/rcodesign.tar.gz' | sha256sum -c - && tar -xzf /tmp/rcodesign.tar.gz -C /tmp '${release}/rcodesign' && install -m 0755 '/tmp/${release}/rcodesign' /usr/local/bin/rcodesign`])
    let secrets = signer
    if (certificate !== undefined && certificatePassword !== undefined) {
      secrets = secrets
        .withMountedSecret('/run/secrets/apple-certificate-base64', certificate)
        .withMountedSecret('/run/secrets/apple-certificate-password', certificatePassword)
        .withEnvVariable('APPLE_CERTIFICATE_FILE', '/run/secrets/apple-certificate-base64')
        .withEnvVariable('APPLE_CERTIFICATE_PASSWORD_FILE', '/run/secrets/apple-certificate-password')
    }
    if (appStoreConnectApiKey !== undefined) {
      secrets = secrets
        .withMountedSecret('/run/secrets/app-store-connect-api-key', appStoreConnectApiKey)
        .withEnvVariable('APPLE_APP_STORE_CONNECT_API_KEY_FILE', '/run/secrets/app-store-connect-api-key')
    }
    const dmg = dag.container().from('golang:1.25-bookworm')
      .withExec(['sh', '-ec', `go install github.com/leaanthony/dmg/cmd/mkdmg@${MACOS_DMG_COMMIT}`])
    const packager = secrets
      .withFile('/usr/local/bin/mkdmg', dmg.file('/go/bin/mkdmg'))
      .withExec(['bash', '/src/tools/ci/macos_sign_package.sh', '/bundle', '/package', target])
    return packager.directory('/package')
  }

  @func()
  async gpuiMacosReleaseBinary(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    macosSdk: Directory,
    sourceRevision: string,
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    return this.gpuiMacosReleaseBinaryBody(source, macosSdk, sourceRevision)
  }

  private async gpuiMacosReleaseBinaryBody(
    source: Directory,
    macosSdk: Directory,
    sourceRevision: string,
  ): Promise<Directory> {
    this.requireSourceRevision(sourceRevision)
    const cargoJobs = await this.probedReleaseCargoJobs(source)
    const target = TAURI_MACOS_EXPERIMENTAL_TARGET
    const architecture = TAURI_MACOS_ARCHITECTURES[target]
    if (architecture === undefined) throw new Error(TAURI_MACOS_TARGET_UNSUPPORTED)
    const features = GPUI_FEATURES.join(',')
    const container = this.macosCrossToolchain(source, macosSdk, cargoJobs, target)
      .withWorkdir('/src')
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: RUST_SOURCE }))
      .with(withMacosReleaseProfile)
      .with(withBuildCommit(sourceRevision.slice(0, BUILD_COMMIT_LENGTH)))
    const builder = this.withCargoTargetCache(container, `${CARGO_MACOS_BUILD_VOLUME_PREFIX}-gpui-${CARGO_RELEASE_DEFAULT_PROFILE}`)
      .withExec(['cargo', 'zigbuild', '--locked', '--release', '-p', GPUI_PACKAGE, '--target', target, '--features', features])
      .withExec(['sh', '-ec', `file target/${target}/release/${GPUI_PACKAGE} | grep -E 'Mach-O 64-bit ${architecture} executable'`])
    const metadata = { sourceRevision, target, package: GPUI_PACKAGE, profile: 'release', features: GPUI_FEATURES, toolchain: RUST_TOOLCHAIN, macosDeploymentTarget: MACOS_DEPLOYMENT_TARGET }
    return this.gpuiReleaseOutput(builder, `target/${target}/release/${GPUI_PACKAGE}`, GPUI_MACOS_OUTPUT, metadata, sourceRevision)
  }

  @func()
  async gpuiLinuxReleaseBinary(
    @argument({ ignore: SOURCE_IGNORE }) source: Directory,
    sourceRevision: string,
  ): Promise<Directory> {
    await this.fetchCargoRegistry(source)
    this.requireSourceRevision(sourceRevision)
    const cargoJobs = await this.probedReleaseCargoJobs(source)
    const architecture = CLI_LINUX_ARCHITECTURES[GPUI_LINUX_TARGET]
    const builder = this.withGnuGateLinker(this.rustToolchainContainer(source, cargoJobs, `${CARGO_CACHE_PREFIX}-gpui-${CARGO_RELEASE_DEFAULT_PROFILE}`))
      .with(withBuildCommit(sourceRevision.slice(0, BUILD_COMMIT_LENGTH)))
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${GPUI_LINUX_TARGET}' || { echo '${GPUI_LINUX_HOST_MISMATCH}' >&2; exit 1; }`])
      .withExec(['cargo', 'build', '--locked', '--release', '-p', GPUI_PACKAGE, '--features', GPUI_FEATURES.join(',')])
      .withExec(['sh', '-ec', `file target/release/${GPUI_PACKAGE} | grep -E 'ELF 64-bit LSB.*${architecture}'`])
    const metadata = { sourceRevision, target: GPUI_LINUX_TARGET, package: GPUI_PACKAGE, profile: 'release', features: GPUI_FEATURES, toolchain: RUST_TOOLCHAIN }
    return this.gpuiReleaseOutput(builder, `target/release/${GPUI_PACKAGE}`, GPUI_LINUX_OUTPUT, metadata, sourceRevision)
  }

  private gpuiReleaseOutput(builder: Container, binaryPath: string, output: string, metadata: object, sourceRevision: string): Directory {
    const installed = builder
      .withExec(['install', '-D', '-m', '0755', binaryPath, `${output}/${GPUI_PACKAGE}`])
      .withWorkdir(output)
      .withExec(['sh', '-ec', `sha256sum ${GPUI_PACKAGE} > ${GPUI_CHECKSUM_FILE}`])
    return dag.directory()
      .withFile(GPUI_PACKAGE, installed.file(`${output}/${GPUI_PACKAGE}`))
      .withFile(GPUI_CHECKSUM_FILE, installed.file(`${output}/${GPUI_CHECKSUM_FILE}`))
      .withNewFile(GPUI_METADATA_FILE, `${JSON.stringify(metadata, null, 2)}\n`)
      .withNewFile(TAURI_MACOS_SOURCE_REVISION_FILE, `${sourceRevision}\n`)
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
