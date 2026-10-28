import { existsSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import ts from 'typescript'
import { describe, expect, it } from 'vitest'
import { registeredCommandPaths, rustTokens } from '@/tests/support/rustSource'
import type { RustToken } from '@/tests/support/rustSource'

const BASELINE_COMMAND_COUNT = 56
const REVIEW_ANALYSIS_COMMANDS = [
  'analyze_pull_request',
  'get_review_analysis_manifest',
  'get_review_analysis_page',
  'get_review_density',
  'set_review_density',
  'get_review_node_expansions',
  'set_review_node_expanded',
  'set_review_nodes_expanded',
  'rank_pull_request_inbox',
  'get_review_file_diff',
  'get_review_image_diff',
  'read_review_image_blob',
] as const
const ROOT = process.cwd()
const REGISTRY_PATH = 'src-tauri/src/lib.rs'
const BINDINGS_PATH = 'src/types/generated/bindings.ts'
const IDENTIFIER = /^[A-Za-z_][A-Za-z_0-9]*$/
const PRIMITIVES: Record<string, string> = {
  String: 'string', bool: 'boolean', u8: 'number', u16: 'number',
  u32: 'number', u64: 'number', usize: 'number', i8: 'number',
  i16: 'number', i32: 'number', i64: 'number', isize: 'number',
  f32: 'number', f64: 'number',
}

type Token = RustToken
type Parameter = { name: string; type: string }
type Signature = { name: string; parameters: Parameter[]; returns: string }

const TAURI_INJECTED_PARAMETER_NAMES = new Set(['AppHandle', 'Window', 'Webview', 'WebviewWindow'])

function isTauriInjectedParameter(type: Token[]): boolean {
  if (type.length === 1) return TAURI_INJECTED_PARAMETER_NAMES.has(String(type[0]))
  if (type.length !== 3 || type[1] !== '::') return false
  return type[0] === 'tauri' && TAURI_INJECTED_PARAMETER_NAMES.has(String(type[2]))
}

function required<T>(value: T | undefined, label: string): T {
  if (value === undefined) throw new Error(`Missing ${label}`)
  return value
}

function group(token: Token | undefined, open: string): Token[] {
  if (typeof token !== 'object' || token.open !== open) {
    throw new Error(`Expected ${open} group, got ${JSON.stringify(token)}`)
  }
  return token.children
}

function splitArguments(tokens: Token[]): Token[][] {
  const parts: Token[][] = []
  let current: Token[] = []
  let depth = 0
  for (const token of tokens) {
    if (token === '<') depth++
    if (token === '>') depth--
    if (depth < 0) throw new Error('Unbalanced Rust generic')
    if (token === ',' && depth === 0) {
      if (!current.length) throw new Error('Empty argument')
      parts.push(current)
      current = []
    } else current.push(token)
  }
  if (depth !== 0) throw new Error('Unclosed Rust generic')
  if (current.length) parts.push(current)
  return parts
}

function registeredCommands(source: string): string[] {
  return registeredCommandPaths(source).map(({ name }) => name)
}

function commandModuleFile(module: string[]): string {
  if (module.length === 0) throw new Error('Command path missing module')
  const [head, ...rest] = module
  if (rest.length === 0) {
    const directoryModule = resolve(ROOT, 'src-tauri/src', head, 'mod.rs')
    return existsSync(directoryModule) ? `src-tauri/src/${head}/mod.rs` : `src-tauri/src/${head}.rs`
  }
  if (rest.length === 1) return `src-tauri/src/${head}/${rest[0]}.rs`
  throw new Error(`Unsupported command module path ${module.join('::')}`)
}

function camelCase(name: string): string {
  return name.replace(/_([a-z])/g, (_, letter: string) => letter.toUpperCase())
}

function rustType(tokens: Token[]): string {
  if (tokens[0] === 'std' && tokens[1] === '::' && tokens[2] === 'result'
    && tokens[3] === '::' && tokens[4] === 'Result') return rustType(tokens.slice(4))
  if (tokens.length === 3 && tokens[0] === 'shared_types' && tokens[1] === '::'
    && typeof tokens[2] === 'string' && IDENTIFIER.test(tokens[2])) return tokens[2]
  if (tokens.length === 3 && tokens[0] === 'implementation' && tokens[1] === '::'
    && tokens[2] === 'ScheduledCorpusSnapshot') return tokens[2]
  if (tokens.length === 5 && tokens[0] === 'workspace_runtime' && tokens[1] === '::'
    && tokens[2] === 'changelog' && tokens[3] === '::' && tokens[4] === 'ChangelogReport') return tokens[4]
  if (tokens.length === 5 && tokens[0] === 'workspace_runtime' && tokens[1] === '::'
    && tokens[2] === 'agent_environment' && tokens[3] === '::'
    && tokens[4] === 'AgentHostApprovalStatus') return tokens[4]
  if (tokens.length === 3 && tokens[0] === 'workers' && tokens[1] === '::'
    && (tokens[2] === 'RemoteWorkerOutputEvent' || tokens[2] === 'RemoteWorkerSubscription')) return tokens[2]

  if (tokens.length === 1) {
    const token = tokens[0]
    if (typeof token === 'object' && token.open === '(' && token.children.length === 0) return 'null'
    if (typeof token === 'string' && IDENTIFIER.test(token)) return PRIMITIVES[token] ?? token
  }
  if (tokens[1] === '<' && tokens[tokens.length - 1] === '>') {
    const args = splitArguments(tokens.slice(2, -1)).map(rustType)
    if (tokens[0] === 'Channel' && args.length === 1) return `TAURI_CHANNEL<${args[0]}>`
    if (tokens[0] === 'Vec' && args.length === 1) return `Array<${args[0]}>`
    if (tokens[0] === 'Option' && args.length === 1) return `${args[0]}|null`
    if (tokens[0] === 'BTreeMap' && args.length === 2) return `Record<${args.join(',')}>`
    if (tokens[0] === 'Result' && args.length === 2) return `Result<${args.join(',')}>`
  }
  throw new Error(`Unsupported Rust type: ${JSON.stringify(tokens)}`)
}

function rustCommands(source: string): Signature[] {
  const tokens = rustTokens(source)
  const commands: Signature[] = []
  let commandAttribute = false
  for (let index = 0; index < tokens.length; index++) {
    if (tokens[index] === '#') {
      const attribute = group(tokens[++index], '[')
      if (attribute[0] === 'tauri' && attribute[1] === '::' && attribute[2] === 'command') {
        if (attribute.length !== 3) throw new Error('Update coverage for Tauri command options')
        commandAttribute = true
      }
    }
    if (tokens[index] !== 'fn' || !commandAttribute) continue
    const name = tokens[++index]
    if (typeof name !== 'string' || !IDENTIFIER.test(name)) throw new Error('Invalid Rust function name')
    const parameters = splitArguments(group(tokens[++index], '(')).flatMap((parameter) => {
      const bindingIndex = parameter[0] === 'mut' ? 1 : 0
      const binding = parameter[bindingIndex]
      if (typeof binding !== 'string' || !IDENTIFIER.test(binding) || parameter[bindingIndex + 1] !== ':') {
        throw new Error('Unsupported Rust parameter')
      }
      const type = parameter.slice(bindingIndex + 2)
      if (type[0] === 'State' && type[1] === '<' && type[type.length - 1] === '>') return []
      if (isTauriInjectedParameter(type)) return []
      return [{ name: camelCase(binding), type: rustType(type) }]
    })
    if (tokens[++index] !== '->') throw new Error(`Missing return type for ${name}`)
    const result: Token[] = []
    while (index + 1 < tokens.length) {
      const next = tokens[index + 1]
      if (typeof next === 'object' && next.open === '{') break
      result.push(next)
      index++
    }
    group(tokens[++index], '{')
    commands.push({ name, parameters, returns: `Promise<${rustType(result)}>` })
    commandAttribute = false
  }
  return commands
}

function typescriptType(node: ts.TypeNode): string {
  if (ts.isArrayTypeNode(node)) return `Array<${typescriptType(node.elementType)}>`
  if (ts.isParenthesizedTypeNode(node)) return typescriptType(node.type)
  if (ts.isUnionTypeNode(node)) return node.types.map(typescriptType).join('|')
  if (ts.isMappedTypeNode(node)) {
    return `Record<${typescriptType(required(node.typeParameter.constraint, 'mapped key'))},${typescriptType(required(node.type, 'mapped value'))}>`
  }
  if (ts.isTypeReferenceNode(node)) {
    const argumentsList = node.typeArguments?.map(typescriptType)
    return node.typeName.getText() + (argumentsList ? `<${argumentsList.join(',')}>` : '')
  }
  return node.getText().replace(/\s+/g, '')
}

function generatedCommands(source: string): Signature[] {
  const file = ts.createSourceFile(BINDINGS_PATH, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  const objects: ts.ObjectLiteralExpression[] = []
  for (const statement of file.statements) {
    if (!ts.isVariableStatement(statement)) continue
    if (!statement.modifiers?.some((modifier) => modifier.kind === ts.SyntaxKind.ExportKeyword)) continue
    for (const declaration of statement.declarationList.declarations) {
      if (ts.isIdentifier(declaration.name) && declaration.name.text === 'commands') {
        if (!declaration.initializer || !ts.isObjectLiteralExpression(declaration.initializer)) {
          throw new Error('Expected exported commands object')
        }
        objects.push(declaration.initializer)
      }
    }
  }
  expect(objects).toHaveLength(1)
  return objects[0].properties.map((member) => {
    if (!ts.isMethodDeclaration(member) || !ts.isIdentifier(member.name) || !member.body) {
      throw new Error(`Unsupported generated command ${member.getText()}`)
    }
    const invokes: string[] = []
    function visit(node: ts.Node) {
      if (ts.isCallExpression(node) && ts.isIdentifier(node.expression) && node.expression.text === 'TAURI_INVOKE') {
        const name = node.arguments[0]
        if (!name || !ts.isStringLiteral(name)) throw new Error('Expected literal IPC command name')
        invokes.push(name.text)
      }
      ts.forEachChild(node, visit)
    }
    visit(member.body)
    expect(invokes, member.name.text).toHaveLength(1)
    expect(member.name.text).toBe(camelCase(invokes[0]))
    const parameters = member.parameters.map((parameter) => {
      if (!ts.isIdentifier(parameter.name) || parameter.questionToken || parameter.dotDotDotToken || parameter.initializer) {
        throw new Error(`Unsupported generated parameter ${parameter.getText()}`)
      }
      return { name: parameter.name.text, type: typescriptType(required(parameter.type, 'parameter type')) }
    })
    return { name: invokes[0], parameters, returns: typescriptType(required(member.type, 'return type')) }
  })
}

function compare(registered: string[], rust: Signature[], generated: Signature[]) {
  const missingExports = registered.filter((name) => !generated.some((command) => command.name === name))
  const extraExports = generated.filter((command) => !registered.includes(command.name)).map(({ name }) => name)
  const signatureDrift = generated.filter((command) => {
    if (!registered.includes(command.name)) return false
    const expected = required(rust.find(({ name }) => name === command.name), `Rust signature ${command.name}`)
    return JSON.stringify(command) !== JSON.stringify(expected)
  }).map(({ name }) => name)
  return { missingExports, extraExports, signatureDrift }
}

function assertPopulation(registered: string[], rust: Signature[], generated: Signature[]) {
  expect(rust.length).toBeGreaterThanOrEqual(BASELINE_COMMAND_COUNT)
  const floor = rust.length
  expect(registered.length).toBeGreaterThanOrEqual(floor)
  expect(generated.length).toBeGreaterThanOrEqual(floor)
  expect(new Set(rust.map(({ name }) => name)).size).toBe(rust.length)
  expect(new Set(registered).size).toBe(registered.length)
  expect(new Set(generated.map(({ name }) => name)).size).toBe(generated.length)
}

const read = (path: string) => readFileSync(resolve(ROOT, path), 'utf8')

function liveSurface() {
  const registeredPaths = registeredCommandPaths(read(REGISTRY_PATH))
  const modulePaths = [...new Set(registeredPaths.map(({ module }) => commandModuleFile(module)))]
  const registered = registeredPaths.map(({ name }) => name)
  const annotated = modulePaths.flatMap((path) => rustCommands(read(path)))
  const rust = annotated.filter(({ name }) => registered.includes(name))
  const generated = generatedCommands(read(BINDINGS_PATH))
  expect(registered.filter((name) => !rust.some((command) => command.name === name))).toEqual([])
  assertPopulation(registered, rust, generated)
  return { registered, rust, generated }
}

const EMPTY_REPORT = { missingExports: [], extraExports: [], signatureDrift: [] }
const FIXTURE_RUST = `
#[tauri::command]
pub fn fixture_command(repo_path: String, state: State<'_, Store>) -> Result<Vec<Item>, IpcError> {}
`
const FIXTURE_BINDING = `export const commands = {
  async fixtureCommand(repoPath: string): Promise<Result<Item[], IpcError>> {
    return TAURI_INVOKE("fixture_command", { repoPath });
  },
}`
const FIXTURE_REGISTRY = 'collect_commands![ipc::fixture_command,]'

function fixtureSurface() {
  const rust = rustCommands(FIXTURE_RUST)
  expect(rust).toHaveLength(1)
  const registered = registeredCommands(FIXTURE_REGISTRY)
  const generated = generatedCommands(FIXTURE_BINDING)
  expect(registered).toHaveLength(rust.length)
  expect(generated).toHaveLength(rust.length)
  return { registered, rust, generated }
}

describe('NGG-32 generated IPC coverage', () => {
  it('matches the private worker Channel generic and retains strict unknown type refusal', () => {
    expect(rustType(rustTokens('Channel<workers::RemoteWorkerOutputEvent>'))).toBe('TAURI_CHANNEL<RemoteWorkerOutputEvent>')
    expect(rustType(rustTokens('Result<workers::RemoteWorkerSubscription, IpcError>'))).toBe('Result<RemoteWorkerSubscription,IpcError>')
    expect(rustType(rustTokens('Option<implementation::ScheduledCorpusSnapshot>'))).toBe('ScheduledCorpusSnapshot|null')
    expect(rustType(rustTokens('workspace_runtime::agent_environment::AgentHostApprovalStatus'))).toBe('AgentHostApprovalStatus')
    expect(rustType(rustTokens('BTreeMap<String, String>'))).toBe('Record<string,string>')
    expect(() => rustType(rustTokens('workers::UnknownAuthority'))).toThrow('Unsupported Rust type')
  })

  it('covers both command populations and Rust signatures', () => {
    const { registered, rust, generated } = liveSurface()
    expect(compare(registered, rust, generated)).toEqual(EMPTY_REPORT)
  })

  it('includes the changelog command in registration, Rust, and generated bindings', () => {
    const { registered, rust, generated } = liveSurface()
    expect(registered).toContain('get_changelog')
    expect(rust.map(({ name }) => name)).toContain('get_changelog')
    expect(generated.map(({ name }) => name)).toContain('get_changelog')
  })

  it('exports all review analysis commands', () => {
    const { registered, rust, generated } = liveSurface()
    const rustNames = rust.map(({ name }) => name)
    const generatedNames = generated.map(({ name }) => name)
    expect(REVIEW_ANALYSIS_COMMANDS).toHaveLength(12)
    for (const name of REVIEW_ANALYSIS_COMMANDS) {
      expect(registered).toContain(name)
      expect(rustNames).toContain(name)
      expect(generatedNames).toContain(name)
    }
  })

  it('excludes only native-injected window parameters from the client signature', () => {
    const { registered, generated } = fixtureSurface()
    const source = FIXTURE_RUST.replace('repo_path: String,', 'repo_path: String, window: tauri::Webview,')
    const rust = rustCommands(source)
    expect(rust).toHaveLength(1)
    expect(compare(registered, rust, generated)).toEqual(EMPTY_REPORT)
    expect(() => rustCommands(source.replace('tauri::Webview', 'custom::Webview'))).toThrow('Unsupported Rust type')
  })

  it('parses mutable Rust parameter bindings without changing the client signature', () => {
    const { registered, generated } = fixtureSurface()
    const rust = rustCommands(FIXTURE_RUST.replace('repo_path: String', 'mut repo_path: String'))
    expect(rust).toHaveLength(1)
    expect(compare(registered, rust, generated)).toEqual(EMPTY_REPORT)
    expect(() => rustCommands(FIXTURE_RUST.replace('repo_path: String', 'mut: String'))).toThrow('Unsupported Rust parameter')
  })

  it('reports exactly the command deliberately omitted from registration', () => {
    const { registered, rust, generated } = fixtureSurface()
    const omitted = required(registered[0], 'fixture command')
    const reduced = registered.filter((name) => name !== omitted)
    expect(reduced).toHaveLength(registered.length - 1)
    expect(compare(reduced, rust, generated)).toEqual({ ...EMPTY_REPORT, extraExports: [omitted] })
  })

  it('reports exactly the missing generated export', () => {
    const { registered, rust, generated } = fixtureSurface()
    const omitted = required(generated[0], 'fixture export').name
    const reduced = generated.filter(({ name }) => name !== omitted)
    expect(reduced).toHaveLength(generated.length - 1)
    expect(compare(registered, rust, reduced)).toEqual({ ...EMPTY_REPORT, missingExports: [omitted] })
  })

  it.each([
    ['argument name', 'repoPath: string', 'wrongName: string'],
    ['argument type', 'repoPath: string', 'repoPath: number'],
    ['argument arity', 'repoPath: string', 'repoPath: string, extra: string'],
    ['return type', 'Result<Item[], IpcError>', 'Result<string, IpcError>'],
  ])('reports %s drift', (_, before, after) => {
    const { registered, rust, generated } = fixtureSurface()
    const changed = generatedCommands(FIXTURE_BINDING.replace(before, after))
    expect(changed).toHaveLength(generated.length)
    expect(compare(registered, rust, changed)).toEqual({ ...EMPTY_REPORT, signatureDrift: registered })
  })

  it('normalizes generated nullable arrays nested in Result', () => {
    const rust = rustCommands(FIXTURE_RUST.replace('Vec<Item>', 'Option<Vec<Item>>'))
    const generated = generatedCommands(FIXTURE_BINDING.replace('Item[]', 'Item[] | null'))
    const registered = registeredCommands(FIXTURE_REGISTRY)
    expect(compare(registered, rust, generated)).toEqual(EMPTY_REPORT)

    const changed = generatedCommands(FIXTURE_BINDING.replace('Item[]', 'Item[] | string'))
    expect(compare(registered, rust, changed)).toEqual({
      ...EMPTY_REPORT,
      signatureDrift: registered,
    })
  })

  it('parses nested groups, comments, strings and trailing commas', () => {
    const { registered, rust, generated } = fixtureSurface()
    const blockComment = ['/', '* nested [ /* inner */ ] *', '/'].join('')
    const lineComment = ['/', '/ ignored command, ]'].join('')
    const source = `fn builder() { let text = "collect_commands![fake]";
      wrap(tauri_specta::collect_commands![${blockComment} ipc::fixture_command, ${lineComment}\n]) }`
    const parsed = registeredCommands(source)
    expect(parsed).toHaveLength(registered.length)
    expect(parsed).toEqual(registered)
    expect(compare(parsed, rust, generated)).toEqual(EMPTY_REPORT)
  })

  it('rejects empty populations before comparing offenders', () => {
    const { registered, rust, generated } = liveSurface()
    expect(() => assertPopulation([], rust, generated)).toThrow()
    expect(() => assertPopulation(registered, rust, [])).toThrow()
    expect(() => assertPopulation(registered, [], generated)).toThrow()
  })
})
