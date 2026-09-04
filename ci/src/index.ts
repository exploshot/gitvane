import { Container, Directory, dag, func, object } from '@dagger.io/dagger'

const RUST_IMAGE = 'rust:1.98-bookworm'
const NODE_IMAGE = 'node:22-bookworm'

@object()
export class Ci {
  private nodeContainer(source: Directory): Container {
    return dag
      .container()
      .from(NODE_IMAGE)
      .withExec(['corepack', 'enable'])
      .withMountedCache('/root/.local/share/pnpm/store', dag.cacheVolume('ngg-pnpm-store'))
      .withWorkdir('/src')
      .withMountedDirectory('/src', source)
  }

  private buildDist(source: Directory): Directory {
    return this.nodeContainer(source)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'build'])
      .directory('/src/dist')
  }

  private rustContainer(source: Directory): Container {
    const dist = this.buildDist(source)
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
      .withMountedDirectory('/src/dist', dist)
  }

  @func()
  lock(source: Directory): File {
    return this.nodeContainer(source)
      .withExec(['pnpm', 'install', '--no-frozen-lockfile'])
      .file('/src/pnpm-lock.yaml')
  }

  @func()
  async fmtCheck(source: Directory): Promise<string> {
    return this.rustContainer(source).withExec(['cargo', 'fmt', '--all', '--', '--check']).stdout()
  }

  @func()
  fmt(source: Directory): Directory {
    return this.rustContainer(source).withExec(['cargo', 'fmt', '--all']).directory('/src')
  }

  @func()
  async clippy(source: Directory): Promise<string> {
    return this.rustContainer(source)
      .withExec(['cargo', 'clippy', '--workspace', '--all-targets', '--', '-D', 'warnings'])
      .stdout()
  }

  @func()
  async test(source: Directory): Promise<string> {
    return this.rustContainer(source).withExec(['cargo', 'test', '--workspace']).stdout()
  }

  @func()
  async vitest(source: Directory): Promise<string> {
    return this.nodeContainer(source)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'test'])
      .stdout()
  }

  @func()
  generateTypes(source: Directory): Directory {
    return this.rustContainer(source)
      .withExec(['cargo', 'run', '--manifest-path', 'src-tauri/Cargo.toml', '--bin', 'generate_types'])
      .directory('/src/src/types/generated')
  }

  @func()
  tauriBuild(source: Directory, target: string): Directory {
    return this.nodeContainer(source)
      .withExec(['pnpm', 'install', '--frozen-lockfile'])
      .withExec(['pnpm', 'build'])
      .withExec(['pnpm', 'tauri', 'build', '--target', target])
      .directory('/src/src-tauri/target')
  }
}
