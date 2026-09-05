import { Container, Directory, File, argument, dag, func, object } from '@dagger.io/dagger'

const YOUTRACK_IMAGE = 'python:3.13-trixie'
const YOUTRACK_TESTS = 'tools/youtrack/tests'
const RUST_IMAGE = 'rust:1.98-bookworm'
const NODE_IMAGE = 'node:22-bookworm'
const SOURCE_IGNORE = ['.git', '.direnv', '**/target', '**/node_modules', '**/dist', '**/.next', '**/.vinext', '**/.wrangler', '**/*.tsbuildinfo', '.env*', '.gate.*']
const PNPM_LOCKFILE = '/src/pnpm-lock.yaml'
const CARGO_LOCKFILE = '/src/Cargo.lock'
const GENERATED_TYPES_PATH = '/src/src/types/generated'

@object()
export class Ci {
  @func()
  async agentqWeb(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    const web = source.directory('tools/agent-queue/web')
    return dag.container()
      .from('node:24-bookworm')
      .withDirectory('/app', dag.directory().withFile('package.json', web.file('package.json')).withFile('package-lock.json', web.file('package-lock.json')))
      .withWorkdir('/app')
      .withEnvVariable('CI', 'true')
      .withExec(['npm', 'ci', '--no-audit', '--no-fund'])
      .withDirectory('/app', web)
      .withExec(['npm', 'run', 'build'])
      .withExec(['npx', 'tsc', '--noEmit', '--incremental', 'false'])
      .withExec(['npx', 'eslint', 'app/page.tsx', 'components/organisms/AgentWorkspace.tsx', 'components/organisms/WorkPackageIntake.tsx', 'components/organisms/GlobalCanvas.tsx', 'lib/request.ts', 'components/molecules/PanelDivider.tsx', 'components/organisms/AgentGraph.tsx', 'components/atoms/WorkspaceIcon.tsx', 'lib/workspace.ts', 'lib/flows.ts', 'lib/flow-library.ts', 'lib/flow-navigation.ts', 'components/organisms/FlowsLibrary.tsx', 'components/organisms/FlowsWorkspace.tsx', 'components/organisms/FlowCanvas.tsx', 'components/molecules/AgentsNavigation.tsx', 'components/templates/MetricsTemplate.tsx', 'components/organisms/MetricsOverview.tsx', 'server/flow-store.ts', 'server/live-flow-proxy.ts', 'components/organisms/LiveFlowPanel.tsx'])
      .withExec(['node', '--experimental-strip-types', '--test', 'tests/flows.test.mjs', 'tests/flow-store.test.mjs', 'tests/flow-navigation.test.mjs'])
      .stdout()
  }

  private nodeContainer(source: Directory): Container {
    return dag
      .container()
      .from(NODE_IMAGE)
      .withExec(['corepack', 'enable'])
      .withMountedCache('/root/.local/share/pnpm/store', dag.cacheVolume('ngg-pnpm-store'))
      .withWorkdir('/src')
      .withMountedDirectory('/src', source)
  }

  private rustToolchainContainer(source: Directory): Container {
    return dag
      .container()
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
        'pkg-config',
      ])
      .withMountedCache('/usr/local/cargo/registry', dag.cacheVolume('ngg-cargo-registry'))
      .withMountedCache('/src/target', dag.cacheVolume('ngg-cargo-target'))
      .withWorkdir('/src')
      .withMountedDirectory('/src', source)
  }

  private generatedTypes(source: Directory): Directory {
    return this.rustToolchainContainer(source)
      .withExec(['cargo', 'run', '--locked', '--manifest-path', 'src-tauri/Cargo.toml', '--bin', 'generate_types'])
      .directory(GENERATED_TYPES_PATH)
  }

  private frontendContainer(source: Directory): Container {
    return this.nodeContainer(source).withMountedDirectory(GENERATED_TYPES_PATH, this.generatedTypes(source))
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
      .withExec(['cargo', 'clippy', '--workspace', '--all-targets', '--', '-D', 'warnings'])
      .stdout()
  }

  @func()
  async test(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.rustToolchainContainer(source).withExec(['cargo', 'test', '--workspace']).stdout()
  }

  @func()
  async agentqTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return dag.container()
      .from('python:3.13-trixie')
      .withExec(['apt-get', 'update'])
      .withExec(['apt-get', 'install', '-y', '--no-install-recommends', 'git', 'make'])
      .withMountedDirectory('/src', source)
      .withWorkdir('/src')
      .withExec(['python3', '-c', "import unittest; suite = unittest.defaultTestLoader.discover('tools/agent-queue/tests'); assert suite.countTestCases() > 0, 'no AgentQ tests discovered'; result = unittest.TextTestRunner(verbosity=2).run(suite); raise SystemExit(not result.wasSuccessful())"])
      .stdout()
  }

  @func()
  async youtrackTests(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return dag.container()
      .from(YOUTRACK_IMAGE)
      .withMountedDirectory('/src', source)
      .withWorkdir('/src')
      .withEnvVariable('LC_ALL', 'C')
      .withExec(['python3', '-c', `import unittest; suite = unittest.defaultTestLoader.discover('${YOUTRACK_TESTS}'); assert suite.countTestCases() > 0, 'no YouTrack tests discovered'`])
      .withExec(['python3', '-m', 'unittest', 'discover', '-s', YOUTRACK_TESTS])
      .stdout()
  }

  @func()
  async verify(@argument({ ignore: SOURCE_IGNORE }) source: Directory, tests: boolean = true): Promise<string> {
    let rust = this.rustToolchainContainer(source)
      .withExec(['cargo', 'fmt', '--all', '--', '--check'])
      .withExec(['cargo', 'clippy', '--workspace', '--all-targets', '--', '-D', 'warnings'])

    if (tests) {
      rust = rust.withExec(['cargo', 'test', '--workspace'])
    }

    const rustOutput = await rust.stdout()
    if (!tests) {
      return rustOutput
    }

    const typecheckOutput = await this.typecheck(source)
    const eslintOutput = await this.eslint(source)
    const frontendOutput = await this.vitest(source)
    const agentqOutput = await this.agentqTests(source)
    const youtrackOutput = await this.youtrackTests(source)
    const agentqWebOutput = await this.agentqWeb(source)
    return `${rustOutput}\n${typecheckOutput}\n${eslintOutput}\n${frontendOutput}\n${agentqOutput}\n${youtrackOutput}\n${agentqWebOutput}`
  }

  @func()
  async vitest(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.frontendContainer(source)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'test'])
      .stdout()
  }

  @func()
  async typecheck(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.frontendContainer(source)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'typecheck'])
      .stdout()
  }

  @func()
  async eslint(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Promise<string> {
    return this.frontendContainer(source)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'lint'])
      .stdout()
  }

  @func()
  generateTypes(@argument({ ignore: SOURCE_IGNORE }) source: Directory): Directory {
    return this.generatedTypes(source)
  }

  @func()
  tauriBuild(@argument({ ignore: SOURCE_IGNORE }) source: Directory, target: string): Directory {
    return this.frontendContainer(source)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'build'])
      .withExec(['pnpm', 'tauri', 'build', '--target', target])
      .directory('/src/src-tauri/target')
  }
}
