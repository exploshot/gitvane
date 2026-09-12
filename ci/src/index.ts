import { Container, Directory, File, type Platform, argument, dag, func, object } from '@dagger.io/dagger'
import { failureSessionProbe, inspectFailureSessionProbe } from './failure-probe.js'
import { VERIFY_LANE_NAMES } from './verify-lane-names.js'
import { MAX_CONCURRENT_LANES, verifyLanes } from './verify-lanes.js'

const YOUTRACK_IMAGE = 'python:3.13-trixie'
const YOUTRACK_TESTS = 'tools/youtrack/tests'
const RUST_IMAGE = 'rust:1.98-bookworm'
const NODE_IMAGE = 'node:22-bookworm'
const AGENTQ_WEB_IMAGE = 'node:24-bookworm'
const PNPM_CACHE_PATH = '/root/.local/share/pnpm/store'
const PNPM_CACHE_VOLUME = 'ngg-pnpm-store'
const PNPM_STORE_SETTING = 'pnpm_config_store_dir'
const CARGO_BUILD_JOBS = '1'
const CARGO_REGISTRY_PATH = '/usr/local/cargo/registry'
const CARGO_REGISTRY_VOLUME = 'ngg-cargo-registry'
const CARGO_TARGET_PATH = '/src/target'
const CARGO_TARGET_VOLUME = 'ngg-cargo-target'
const GENERATED_TYPES_TARGET_VOLUME = 'ngg-cargo-target-generated-types'
const CARGO_SNAPSHOT = ['python3', '/src/tools/ci/cargo_snapshot.py']
const RUST_SOURCE = ['Cargo.toml', 'Cargo.lock', 'rustfmt.toml', 'rust-toolchain.toml', 'crates/**', 'src-tauri/**', 'tools/tauri-mcp/vendor/**', 'vendor/git2/**', 'vendor/libgit2-sys/**', 'tools/ci/**', 'ci/src/index.ts']
const FRONTEND_SOURCE = ['package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml', 'vite.config.ts', 'tsconfig*', 'eslint*', 'postcss.config.cjs', 'tailwind.config.ts', 'src/**', 'qa/**/*.ts', 'index.html']
const FRONTEND_TEST_SOURCE = ['src-tauri/src/**', 'src-tauri/capabilities/**', 'src-tauri/tauri*.conf.json', 'crates/shared-types/src/remote_connect.rs', 'crates/shared-types/src/remote_protocol.rs']
const ESLINT_SOURCE = ['**/*.js', '**/*.mjs', '**/*.cjs', '**/*.ts', '**/*.tsx', '**/*.mts', '**/*.cts', '**/*.vue']
const ESLINT_SOURCE_IGNORE = ['vendor/**', 'dist/**', 'docs/**', 'node_modules/**', 'src/types/generated/**', 'src-tauri/**', 'ci/**', 'tools/agent-queue/web/**', 'tools/tauri-mcp/**', '.claude/**']
const ESLINT_INSTALL_SOURCE = ['package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml']
const AGENTQ_SOURCE = ['tools/agent-queue/**']
const AGENTQ_SOURCE_IGNORE = ['tools/agent-queue/web/**']
const YOUTRACK_SOURCE = ['tools/youtrack/**', '.claude/hooks/guard-yt.py', '.claude/hooks/session-start.sh']
const CI_TEST_SOURCE = ['ci/src/index.ts', 'ci/src/verify-lanes.ts', 'ci/src/verify-lane-names.ts', 'ci/tests/**', 'tools/ci/daemon_bundle.py', 'tools/ci/lane_population.py', 'crates/daemon/tests/ssh_owned_process.rs', 'Makefile', 'eslint.config.js', 'tsconfig.json', 'vite.config.ts']
const SOURCE_FILTER_PROBE = '/source-filter-probe'
const SOURCE_FILTER_PATHS = ['src/control.ts', 'tools/youtrack/yt', '.claude/hooks/guard-yt.py', '.claude/hooks/session-start.sh', '.claude/briefs/control.md', '.claude/worktrees/agent-probe/src/types/generated/bindings.ts', '.claude/worktrees/agent-probe/tools/agent-queue/web/broken.test.mjs', '.claude/worktrees/agent-probe/.git']
const SOURCE_IGNORE = ['.DS_Store', '**/.DS_Store', '.claude/worktrees', '.claude/worktrees/**', '.git', '.direnv', '**/target', '**/node_modules', '**/.pnpm-store', '**/dist', '**/.next', '**/.vinext', '**/.wrangler', '**/*.tsbuildinfo', '.env*', '.gate.*']
const AGENTQ_WEB_SOURCE = 'tools/agent-queue/web'
const AGENTQ_WEB_WORKDIR = '/app'
const AGENTQ_WEB_LOCKFILE = '/app/pnpm-lock.yaml'
const AGENTQ_WEB_LOCKFILE_EMPTY = 'tools/agent-queue/web/pnpm-lock.yaml: generation produced no nonempty lockfile'
const AGENTQ_WEB_LOCKFILE_INVALID = 'tools/agent-queue/web/pnpm-lock.yaml: lockfile does not satisfy manifests or dependency resolution failed'
const PNPM_LOCKFILE = '/src/pnpm-lock.yaml'
const CARGO_LOCKFILE = '/src/Cargo.lock'
const GENERATED_TYPES_PATH = '/src/src/types/generated'
const DIESEL_CLI_VERSION = '2.3.3'
const SQL_STORE_DIR = '/src/crates/store'
const SQL_MIGRATIONS_DIR = '/src/crates/store/migrations'
const SQL_SCHEMA_DATABASE = '/tmp/schema-probe.sqlite3'
const SQL_SCHEMA_PATH = '/src/crates/store/src/sql/schema.rs'
const SQL_SCHEMA_GENERATED = '/tmp/schema-generated.rs'
const SQL_SCHEMA_RUSTFMT_CONFIG = '/src/rustfmt.toml'
const SQL_SCHEMA_RUSTFMT_EDITION = '2021'
const SQL_SCHEMA_SOURCE = ['crates/store/migrations/**', 'crates/store/diesel.toml', 'crates/store/schema.patch', 'crates/store/src/sql/schema.rs', 'rustfmt.toml', 'rust-toolchain.toml']
const SQL_SCHEMA_TABLE_BLOCK = 'diesel::table! {'
const SQL_SCHEMA_TABLE_QUERY = "select count(*) from sqlite_master where type = 'table' and name not like 'sqlite_%'"
const SQL_SCHEMA_NO_MIGRATIONS = 'crates/store/migrations: no up.sql migration to apply'
const SQL_SCHEMA_NO_TABLES = 'crates/store/migrations: the applied migrations created no table'
const SQL_SCHEMA_TABLE_MISMATCH = 'crates/store/src/sql/schema.rs: print-schema emitted fewer diesel::table! blocks than the migrated database has tables'
const SQL_SCHEMA_DRIFT = 'crates/store/src/sql/schema.rs: committed schema differs from diesel print-schema plus schema.patch'
const SQL_SCHEMA_REGENERATED = 'crates/store/src/sql/schema.rs regenerated; diesel::table! blocks:'
const SQL_SCHEMA_MATCHED = 'crates/store/src/sql/schema.rs matches the migrations; diesel::table! blocks:'
const MUSL_IMAGE = 'rust:1.98-alpine3.23@sha256:4743b6231029d726d7a0f81d730a7c9f4eff23225a4499c01e275efb5e260235'
const MUSL_RUNTIME_IMAGE = 'alpine:3.23@sha256:fd791d74b68913cbb027c6546007b3f0d3bc45125f797758156952bc2d6daf40'
const MUSL_PACKAGES = ['build-base', 'musl-dev', 'pkgconf', 'openssl-dev', 'openssl-libs-static', 'zlib-dev', 'zlib-static', 'python3', 'git']
const MUSL_PLATFORMS: Record<string, Platform | undefined> = { 'aarch64-unknown-linux-musl': 'linux/arm64' as Platform, 'x86_64-unknown-linux-musl': 'linux/amd64' as Platform }
const MUSL_TARGET_UNSUPPORTED = 'musl lanes require aarch64-unknown-linux-musl or x86_64-unknown-linux-musl'
const MUSL_LINT_TARGET = 'x86_64-unknown-linux-musl'
const MUSL_GATED_TEST = 'ssh_owned_process'
const MUSL_GATED_TEST_SOURCE = 'crates/daemon/tests/ssh_owned_process.rs'
const DAEMON_PACKAGE = 'gitvane-daemon'
const DAEMON_CACHE_PREFIX = 'ngg-daemon'
const DAEMON_RELEASE_CACHE = 'rust-1.98-release'
const DAEMON_LINT_CACHE = 'rust-1.98-clippy'
const REMOTE_LIVE_PACKAGE = 'providers-remote'
const REMOTE_LIVE_COMPILER_ARTIFACT = 'compiler-artifact'
const LANE_POPULATION = ['python3', '/src/tools/ci/lane_population.py']
const LANE_POPULATION_HEADERS = 'headers'
const LANE_POPULATION_GATED = 'gated'
const LANE_RUN_ID_VARIABLE = 'NGG_LANE_RUN_ID'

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
  private muslPlatform(target: string): Platform {
    const platform = MUSL_PLATFORMS[target]
    if (platform === undefined) throw new Error(MUSL_TARGET_UNSUPPORTED)
    return platform
  }

  private muslContainer(source: Directory, target: string, cacheVolume: string): Container {
    const targetEnvironment = target.toUpperCase().replaceAll('-', '_')
    return dag.container({ platform: this.muslPlatform(target) })
      .from(MUSL_IMAGE)
      .withExec(['apk', 'add', '--no-cache', ...MUSL_PACKAGES])
      .withEnvVariable('CARGO_BUILD_JOBS', CARGO_BUILD_JOBS)
      .withEnvVariable('NGG_CARGO_CACHE_TARGET', CARGO_TARGET_PATH)
      .withEnvVariable('OPENSSL_STATIC', '1')
      .withEnvVariable('OPENSSL_NO_VENDOR', '1')
      .withEnvVariable('LIBZ_SYS_STATIC', '1')
      .withEnvVariable(`CARGO_TARGET_${targetEnvironment}_RUSTFLAGS`, '-C target-feature=+crt-static')
      .withEnvVariable(`CARGO_TARGET_${targetEnvironment}_LINKER`, 'gcc')
      .withEnvVariable('CC', 'gcc')
      .withEnvVariable('AR', 'ar')
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withDirectory('/src', source, { include: RUST_SOURCE })
      .withMountedCache(CARGO_TARGET_PATH, dag.cacheVolume(cacheVolume))
      .withWorkdir('/src')
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${target}'`])
      .withExec(['cargo', 'fetch', '--locked', '--target', target])
  }

  @func()
  async daemonBundle(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string): Promise<Directory> {
    const release = `/src/target/${target}/release`
    const builder = this.muslContainer(source, target, `${DAEMON_CACHE_PREFIX}-${target}-${DAEMON_RELEASE_CACHE}`)
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--release', '-p', DAEMON_PACKAGE, '--bins', '--target', target])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '--release', '-p', DAEMON_PACKAGE, '--target', target, '--bin', 'gitvane-daemon', '--test', 'probe', '--test', 'process', '--test', 'dependency_boundary', '--test', 'prepare_bootstrap', '--test', 'owned_process', '--test', MUSL_GATED_TEST, '--no-fail-fast'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '--release', '-p', 'shared-types', '-p', 'providers-remote', '--target', target, '--test', 'daemon_artifact', '--no-fail-fast'])
      .withExec(['mkdir', '/bundle'])
      .withExec(['cp', `${release}/gitvane-daemon`, '/bundle/gitvane-daemon'])
      .withExec(['python3', '/src/tools/ci/daemon_bundle.py', '/bundle', target, '/src/Cargo.toml', `${release}/verify_daemon_bundle`])
    const runtime = dag.container({ platform: this.muslPlatform(target) })
      .from(MUSL_RUNTIME_IMAGE)
      .withDirectory('/bundle', builder.directory('/bundle'))
      .withExec(['timeout', '15', '/bundle/gitvane-daemon', '--probe'])
    await runtime.sync()
    return runtime.directory('/bundle')
  }

  @func()
  async muslClippy(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.muslContainer(source, MUSL_LINT_TARGET, `${DAEMON_CACHE_PREFIX}-${MUSL_LINT_TARGET}-${DAEMON_LINT_CACHE}`), runId)
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '-p', DAEMON_PACKAGE, '--all-targets', '--target', MUSL_LINT_TARGET, '--', '-D', 'warnings'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_GATED, MUSL_GATED_TEST_SOURCE, '--locked', '-p', DAEMON_PACKAGE, '--all-targets', '--target', MUSL_LINT_TARGET, '--message-format=json', '--', '-D', 'warnings'])
      .stdout()
  }

  @func()
  async remoteLiveTestBin(@argument({ ignore: SOURCE_IGNORE }) source: Directory, testName: string): Promise<File> {
    const builder = this.rustToolchainContainer(source)
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', REMOTE_LIVE_PACKAGE, '--test', testName, '--no-run', '--message-format=json'])
    const executablePath = remoteLiveTestExecutablePath(await builder.stdout(), testName)
    const bundlePath = `/bundle/${testName}`
    const bundle = builder.withExec(['install', '-D', executablePath, bundlePath])
    await bundle.sync()
    return bundle.file(bundlePath)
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
  tauriMcpCargoLock(@argument({ ignore: SOURCE_IGNORE }) source: Directory): File {
    return this.rustToolchainContainer(source)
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
      .withExec(['node', '--test', 'tests/runtime.test.mjs'])
      .stdout()
  }

  @func()
  async tauriMcpRust(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    const overlay = await source.file('src-tauri/tauri.mcp.conf.json').contents()
    return this.rustToolchainContainer(source)
      .withExec([...CARGO_SNAPSHOT, 'check', '--locked', '-p', 'ngg', '--bin', 'ngg'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'ngg', '--features', 'mcp-bridge', '--test', 'mcp_authentication'])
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

  private rustToolchainContainer(source: Directory, targetVolume: string = CARGO_TARGET_VOLUME): Container {
    return dag
      .container()
      .from(RUST_IMAGE)
      .withEnvVariable('CARGO_BUILD_JOBS', CARGO_BUILD_JOBS)
      .withEnvVariable('NGG_CARGO_CACHE_TARGET', CARGO_TARGET_PATH)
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
        'pkg-config',
        'python3',
      ])
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withWorkdir('/src')
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: RUST_SOURCE }))
      .withMountedCache(CARGO_TARGET_PATH, dag.cacheVolume(targetVolume))
  }

  private generatedTypes(source: Directory): Directory {
    return this.rustToolchainContainer(source, GENERATED_TYPES_TARGET_VOLUME)
      .withExec([...CARGO_SNAPSHOT, 'run', '--locked', '--manifest-path', 'src-tauri/Cargo.toml', '--bin', 'generate_types'])
      .directory(GENERATED_TYPES_PATH)
  }

  private frontendContainer(source: Directory): Container {
    return this.withGeneratedTypes(
      this.nodeContainer(dag.directory().withDirectory('/', source, { include: FRONTEND_SOURCE })),
      source,
    )
  }

  private withGeneratedTypes(container: Container, source: Directory): Container {
    return container.withMountedDirectory(GENERATED_TYPES_PATH, this.generatedTypes(source))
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

  private dieselContainer(): Container {
    return dag.container()
      .from(RUST_IMAGE)
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'sqlite3', 'libsqlite3-dev'])
      .withMountedCache(CARGO_REGISTRY_PATH, dag.cacheVolume(CARGO_REGISTRY_VOLUME))
      .withExec(['cargo', 'install', 'diesel_cli', '--version', DIESEL_CLI_VERSION, '--no-default-features', '--features', 'sqlite', '--locked'])
  }

  private sqlSchemaContainer(source: Directory): Container {
    return this.dieselContainer()
      .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: SQL_SCHEMA_SOURCE }))
      .withWorkdir(SQL_STORE_DIR)
      .withEnvVariable('DATABASE_URL', SQL_SCHEMA_DATABASE)
      .withExec(['sh', '-ec', [
        `set -- ${SQL_MIGRATIONS_DIR}/*/up.sql`,
        `test -f "$1" || { echo '${SQL_SCHEMA_NO_MIGRATIONS}' >&2; exit 1; }`,
        `for migration in "$@"; do sqlite3 ${SQL_SCHEMA_DATABASE} ".read $migration"; done`,
        `tables=$(sqlite3 ${SQL_SCHEMA_DATABASE} "${SQL_SCHEMA_TABLE_QUERY}")`,
        `test "$tables" -ge 1 || { echo '${SQL_SCHEMA_NO_TABLES}' >&2; exit 1; }`,
        `diesel print-schema > ${SQL_SCHEMA_GENERATED}`,
        `rustfmt --edition ${SQL_SCHEMA_RUSTFMT_EDITION} --config-path ${SQL_SCHEMA_RUSTFMT_CONFIG} ${SQL_SCHEMA_GENERATED}`,
        `blocks=$(grep -c '^${SQL_SCHEMA_TABLE_BLOCK}$' ${SQL_SCHEMA_GENERATED} || true)`,
        `test "$blocks" -eq "$tables" || { echo '${SQL_SCHEMA_TABLE_MISMATCH}' "$blocks of $tables" >&2; exit 1; }`,
        `echo '${SQL_SCHEMA_REGENERATED}' "$blocks"`,
      ].join('\n')])
  }

  @func()
  sqlSchema(@argument({ ignore: SOURCE_IGNORE }) source: Directory): File {
    return this.sqlSchemaContainer(source).file(SQL_SCHEMA_GENERATED)
  }

  @func()
  async sqlSchemaCheck(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.sqlSchemaContainer(source), runId)
      .withExec(['sh', '-ec', [
        `diff -u ${SQL_SCHEMA_PATH} ${SQL_SCHEMA_GENERATED} || { echo '${SQL_SCHEMA_DRIFT}' >&2; exit 1; }`,
        `blocks=$(grep -c '^${SQL_SCHEMA_TABLE_BLOCK}$' ${SQL_SCHEMA_PATH} || true)`,
        `echo '${SQL_SCHEMA_MATCHED}' "$blocks"`,
      ].join('\n')])
      .stdout()
  }

  @func()
  cargoLock(@argument({ ignore: SOURCE_IGNORE }) source: Directory): File {
    return this.rustToolchainContainer(source)
      .withExec(['cargo', 'generate-lockfile'])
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
    return this.rustToolchainContainer(source).withExec(['cargo', 'fmt', '--all', '--', '--check']).stdout()
  }

  @func()
  fmt(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Directory {
    return this.rustToolchainContainer(source).withExec(['cargo', 'fmt', '--all']).directory('/src')
  }

  @func()
  async clippy(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source)
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--workspace', '--all-targets', '--keep-going', '--', '-D', 'warnings'])
      .stdout()
  }

  @func()
  async test(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source).withExec([...CARGO_SNAPSHOT, 'test', '--workspace', '--no-fail-fast']).stdout()
  }

  @func()
  async cargoSnapshotTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string): Promise<string> {
    if (runId.length === 0) throw new Error('Cargo snapshot acceptance run ID is required')
    return this.rustToolchainContainer(source)
      .withEnvVariable('NGG_CARGO_REAL_ACCEPTANCE', '1')
      .withEnvVariable('NGG_CARGO_REAL_RUN_ID', runId)
      .withExec(['python3', 'tools/ci/acceptance/cargo_snapshot_real.py'])
      .stdout()
  }

  @func()
  async desktopLeases(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source)
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'ngg', '--lib', 'desktop_'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'ngg', '--test', 'desktop_workers_uninitialized', '--test', 'desktop_transport', '--test', 'core_commands', '--test', 'context_menu_commands', '--test', 'checkout', '--test', 'ipc_dispatch', '--test', 'jobs', '--test', 'repository_scope', '--test', 'repository_scope_coverage', '--no-fail-fast'])
      .stdout()
  }

  @func()
  async storeSqlTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'store',
        '--test', 'sql_schema', '--test', 'sql_pull_request_sync', '--test', 'sql_migrations',
        '--test', 'sql_roundtrip', '--test', 'sql_types', '--test', 'sql_permissions',
        '--test', 'sql_worker', '--test', 'sql_backup', '--test', 'sql_invariants', '--no-fail-fast'])
      .stdout()
  }

  @func()
  async leaseContracts(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source)
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'shared-types', '--test', 'agent_lease_advisory'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'workspace-runtime', '--test', 'lease_gate', '--test', 'mutations', '--test', 'guarded_transport', '--test', 'dependency_boundary', '--no-fail-fast'])
      .stdout()
  }

  // NGG-302
  @func()
  async watchRecoveryTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'git-engine', '--test', 'watch_paths_recovery_roots', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'workspace-runtime', '--test', 'repository_watch', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'daemon-binding', '--test', 'pull_watch_recovery', '--no-fail-fast'])
      .stdout()
  }

  private withLaneRunId(container: Container, runId: string): Container {
    return runId.length === 0 ? container : container.withEnvVariable(LANE_RUN_ID_VARIABLE, runId)
  }

  @func()
  async daemonLifecycleTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source), runId)
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', DAEMON_PACKAGE, '--bin', 'gitvane-daemon', '--test', 'owned_process', '--test', 'process', '--test', 'prepare_bootstrap', '--test', 'probe', '--test', 'dependency_boundary', '--no-fail-fast'])
      .stdout()
  }

  @func()
  async daemonBootstrapContract(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source)
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'shared-types', '--test', 'daemon_bootstrap', '--test', 'remote_connect', '--no-fail-fast'])
      .stdout()
  }

  @func()
  async ownedWorkerTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source)
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--locked', '-p', 'agents', '--all-targets', '--', '-D', 'warnings'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'agents', '--lib', '--test', 'worker', '--test', 'leases', '--test', 'process', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'daemon-binding', '--test', 'lease_gate', '--test', 'worker_binding', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers-remote', '--test', 'lease_transport', '--test', 'worker_transport', '--no-fail-fast'])
      .stdout()
  }

  @func()
  async runtimeOwnershipTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.rustToolchainContainer(source), runId)
      .withExec([...CARGO_SNAPSHOT, 'build', '--locked', '--workspace'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'shared-errors', '--test', 'worker'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'providers-remote', '--lib', '--test', 'ssh_launcher', '--test', 'ssh_staging', '--test', 'ssh_bootstrap', '--test', 'ssh_connect', '--test', 'transport', '--no-fail-fast'])
      .withExec([...LANE_POPULATION, LANE_POPULATION_HEADERS, '--locked', '-p', 'ngg', '--lib', 'remote_connections::'])
      .stdout()
  }

  @func()
  async historyIndexRangeBenchmark(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string, revisionLabel: string): Promise<string> {
    if (runId.length === 0 || revisionLabel.length === 0) throw new Error('Benchmark run ID and revision label are required')
    return this.rustToolchainContainer(source)
      .withEnvVariable('HISTORY_BENCH_RUN_ID', runId)
      .withEnvVariable('HISTORY_BENCH_REVISION', revisionLabel)
      .withExec([...CARGO_SNAPSHOT, 'bench', '--locked', '-p', 'store', '--bench', 'commit_index_range'])
      .stdout()
  }

  @func()
  async historyIndexTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source)
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'workspace-runtime', '--test', 'jobs', '--test', 'graph_cache'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'git-engine', '--test', 'history_stream', '--test', 'first_parent_history', '--test', 'seed_header_snapshot', '--test', 'initial_commit_graph', '--no-fail-fast'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'git-engine', '--lib', 'history_topology::tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'store', '--test', 'commit_index'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'workspace-runtime', '--lib', 'history_index::tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'ngg', '--lib', 'indexed_read_dispatch_tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'ngg', '--lib', 'history_status_dispatch_tests'])
      .withExec([...CARGO_SNAPSHOT, 'test', '-p', 'ngg', '--test', 'repository_scope_coverage'])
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
      .withExec(['python3', '-c', `import unittest; suite = unittest.defaultTestLoader.discover('${YOUTRACK_TESTS}'); assert suite.countTestCases() > 0, 'no YouTrack tests discovered'`])
      .withExec(['python3', '-m', 'unittest', 'discover', '-s', YOUTRACK_TESTS])
      .stdout()
  }

  @func()
  async ciTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    let probe = dag.directory()
    for (const path of SOURCE_FILTER_PATHS) {
      probe = probe.withNewFile(path, 'NGG-118 intentionally invalid probe content\n')
    }
    return this.withLaneRunId(
      dag.container()
        .from(NODE_IMAGE)
        .withExec(['apt-get', 'update'])
        .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'make', 'python3'])
        .withMountedDirectory('/src', dag.directory().withDirectory('/', source, { include: CI_TEST_SOURCE }))
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/original`, probe)
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/source`, dag.directory().withDirectory('/', probe, { exclude: SOURCE_IGNORE }))
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/eslint`, dag.directory().withDirectory('/', probe, { include: ESLINT_SOURCE, exclude: ESLINT_SOURCE_IGNORE }))
        .withMountedDirectory(`${SOURCE_FILTER_PROBE}/youtrack`, dag.directory().withDirectory('/', probe, { include: YOUTRACK_SOURCE }))
        .withEnvVariable('NGG_SOURCE_FILTER_PROBE', SOURCE_FILTER_PROBE)
        .withWorkdir('/src'),
      runId,
    )
      .withExec(['node', '--experimental-strip-types', '--test', 'ci/tests/verify-lanes.test.mjs'])
      .withExec(['python3', '-c', "import unittest; suite = unittest.defaultTestLoader.discover('ci/tests'); assert suite.countTestCases() > 0, 'no CI tests discovered'; result = unittest.TextTestRunner(verbosity=2).run(suite); raise SystemExit(not result.wasSuccessful())"])
      .stdout()
  }

  @func()
  async verify(@argument({ ignore: SOURCE_IGNORE }) source: Directory, tests: boolean = true, runId: string = ''): Promise<string> {
    let rust = this.withLaneRunId(this.rustToolchainContainer(source), runId)
      .withExec(['python3', 'tools/ci/resource_observation.py', '--cargo-jobs', CARGO_BUILD_JOBS, '--lane-concurrency', String(MAX_CONCURRENT_LANES)])
      .withExec(['cargo', 'fmt', '--all', '--', '--check'])
      .withExec(['python3', '-m', 'unittest', 'discover', '-s', 'tools/ci/tests'])
      .withExec([...CARGO_SNAPSHOT, 'clippy', '--workspace', '--all-targets', '--keep-going', '--', '-D', 'warnings'])

    if (tests) {
      await this.generatedTypes(source).sync()
      const cargoRealRunId = runId.length === 0 ? 'full-verify' : `full-verify-${runId}`
      rust = rust.withEnvVariable('NGG_CARGO_REAL_ACCEPTANCE', '1')
        .withEnvVariable('NGG_CARGO_REAL_RUN_ID', cargoRealRunId)
        .withExec(['python3', 'tools/ci/acceptance/cargo_snapshot_real.py'])
        .withExec([...CARGO_SNAPSHOT, 'test', '--workspace', '--no-fail-fast'])
        .withExec([...CARGO_SNAPSHOT, 'test', '--locked', '-p', 'ngg', '--features', 'mcp-bridge', '--test', 'mcp_authentication'])
    }

    const laneRunners: Record<(typeof VERIFY_LANE_NAMES)[number], () => Promise<string>> = {
      rust: () => rust.stdout(),
      muslClippy: () => this.muslClippy(source, runId),
      typecheck: () => this.typecheck(source, runId),
      eslint: () => this.eslint(source, runId),
      vitest: () => this.vitest(source, runId),
      agentqTests: () => this.agentqTests(source, runId),
      youtrackTests: () => this.youtrackTests(source, runId),
      agentqWeb: () => this.agentqWeb(source, runId),
      tauriMcp: () => this.tauriMcpTests(source, runId),
      ciTests: () => this.ciTests(source, runId),
      sqlSchema: () => this.sqlSchemaCheck(source, runId),
    }
    const laneNames: ReadonlyArray<(typeof VERIFY_LANE_NAMES)[number]> = tests
      ? VERIFY_LANE_NAMES
      : VERIFY_LANE_NAMES.slice(0, 1)
    const lanes = laneNames.map(name => ({ name, run: laneRunners[name] }))

    return verifyLanes(lanes)
  }

  @func()
  async vitest(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.frontendContainer(source), runId)
      .withDirectory('/src', dag.directory().withDirectory('/', source, { include: FRONTEND_TEST_SOURCE }))
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'test'])
      .stdout()
  }

  @func()
  async typecheck(@argument({ ignore: SOURCE_IGNORE }) source: Directory, runId: string = ''): Promise<string> {
    return this.withLaneRunId(this.frontendContainer(source), runId)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'typecheck'])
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
  generateTypes(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Directory {
    return this.generatedTypes(source)
  }

  @func()
  tauriBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string, qaMcp: boolean = false): Directory {
    if (!['aarch64-unknown-linux-gnu', 'x86_64-unknown-linux-gnu'].includes(target)) {
      throw new Error('Native Linux Tauri builds support only aarch64/x86_64 GNU targets; cross-compilation is unavailable')
    }
    const frontend = this.frontendContainer(source)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'build'])
    const overlay = JSON.stringify({ build: {
      beforeBuildCommand: '',
      runner: { cmd: '/src/tools/ci/tauri-cargo.sh', cwd: '/src' },
    } })
    const args = ['node', '/src/node_modules/@tauri-apps/cli/tauri.js', 'build', '--no-bundle', '--target', target]
    if (qaMcp) args.push('--debug', '--features', 'mcp-bridge', '--config', 'src-tauri/tauri.mcp.conf.json')
    args.push('--config', overlay, '--', '--locked', '--manifest-path', '/src/src-tauri/Cargo.toml')
    const profile = qaMcp ? 'debug' : 'release'
    const builder = this.rustToolchainContainer(source)
      .withExec(['sh', '-ec', `rustc -vV | grep -Fx 'host: ${target}' || { echo 'Requested Tauri target must match the engine native Rust host' >&2; exit 1; }`])
      .withFile('/usr/local/bin/node', dag.container().from(NODE_IMAGE).file('/usr/local/bin/node'))
      .withMountedDirectory('/src/node_modules', frontend.directory('/src/node_modules'))
      .withMountedDirectory('/src/dist', frontend.directory('/src/dist'))
      .withExec(['python3', '/src/tools/ci/tauri_frontend_fingerprint.py'])
      .withExec(['chmod', '+x', '/src/tools/ci/tauri-cargo.sh'])
      .withExec(args)
      .withExec(['install', '-D', `/src/target/${target}/${profile}/ngg`, '/tauri-output/ngg'])
    return dag.directory().withFile('ngg', builder.file('/tauri-output/ngg'))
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
