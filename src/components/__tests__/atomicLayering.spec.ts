import { posix } from 'node:path'
import ts from 'typescript'
import { describe, expect, it } from 'vitest'
import { parse } from 'vue/compiler-sfc'

const componentSources = import.meta.glob<string>('/src/components/**/*.vue', {
  query: '?raw', import: 'default', eager: true,
})
const composableSources = import.meta.glob<string>('/src/composables/**/*.ts', {
  query: '?raw', import: 'default', eager: true,
})
const layerRank = new Map([
  ['atoms', 0], ['molecules', 1], ['organisms', 2], ['templates', 3], ['views', 4],
])
const rawControlTags = new Set(['input', 'button', 'select', 'textarea'])
const MIN_COMPONENT_FILES = 250
const MIN_ATOM_FILES = 30

function assertPopulation(): void {
  const paths = Object.keys(componentSources)
  const atoms = paths.filter(path => path.startsWith('/src/components/atoms/'))
  expect(paths.length).toBeGreaterThanOrEqual(MIN_COMPONENT_FILES)
  expect(atoms.length).toBeGreaterThanOrEqual(MIN_ATOM_FILES)
}

function importedModules(path: string, source: string): string[] {
  const scripts = path.endsWith('.ts') ? [source] : (() => {
    const parsed = parse(source, { filename: path })
    expect(parsed.errors, path).toEqual([])
    return [parsed.descriptor.script?.content, parsed.descriptor.scriptSetup?.content]
      .filter((content): content is string => content !== undefined)
  })()
  return scripts.flatMap(script => {
    const tree = ts.createSourceFile(path, script, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
    const modules: string[] = []
    function visit(node: ts.Node): void {
      if ((ts.isImportDeclaration(node) && node.importClause?.isTypeOnly !== true
        && (node.importClause?.namedBindings === undefined || !ts.isNamedImports(node.importClause.namedBindings)
          || node.importClause.namedBindings.elements.some(element => !element.isTypeOnly)))
        || (ts.isExportDeclaration(node) && !node.isTypeOnly)) {
        if (node.moduleSpecifier !== undefined && ts.isStringLiteral(node.moduleSpecifier)) {
          modules.push(node.moduleSpecifier.text)
        }
      }
      if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
        const argument = node.arguments[0]
        if (argument !== undefined && ts.isStringLiteral(argument)) modules.push(argument.text)
      }
      ts.forEachChild(node, visit)
    }
    visit(tree)
    return modules
  })
}

function resolvedModule(path: string, module: string): string | null {
  if (module.startsWith('@/')) return `/src/${module.slice(2)}`
  if (module.startsWith('/src/')) return module
  if (module.startsWith('.')) return posix.resolve(posix.dirname(path), module)
  return null
}

function usesStore(path: string, visited = new Set<string>()): boolean {
  if (visited.has(path)) return false
  visited.add(path)
  const source = composableSources[path]
  if (source === undefined) return false
  const tree = ts.createSourceFile(path, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  let callsStore = false
  function visit(node: ts.Node): void {
    if (ts.isCallExpression(node) && ts.isIdentifier(node.expression)
      && /^use[A-Z]\w*Store$/.test(node.expression.text)) callsStore = true
    ts.forEachChild(node, visit)
  }
  visit(tree)
  if (callsStore) return true
  return importedModules(path, source).some(module => {
    const target = resolvedModule(path, module)
    if (target === null) return false
    if (target.startsWith('/src/stores/')) return true
    return target.startsWith('/src/composables/') && usesStore(target.endsWith('.ts') ? target : `${target}.ts`, visited)
  })
}

function rawControls(path: string, source: string): string[] {
  const parsed = parse(source, { filename: path })
  expect(parsed.errors, path).toEqual([])
  expect(parsed.descriptor.template?.ast, path).toBeDefined()
  const offenders: string[] = []
  function visit(node: unknown): void {
    if (typeof node !== 'object' || node === null) return
    if ('tag' in node && typeof node.tag === 'string' && rawControlTags.has(node.tag)) {
      offenders.push(`${path}: <${node.tag}>`)
    }
    if ('children' in node && Array.isArray(node.children)) node.children.forEach(visit)
  }
  visit(parsed.descriptor.template?.ast)
  return offenders
}

describe('atomic component layering', () => {
  it('places native controls only in atoms', () => {
    assertPopulation()
    const violations = Object.entries(componentSources).flatMap(([path, source]) =>
      path.startsWith('/src/components/atoms/') ? [] : rawControls(path, source))
    expect(violations).toEqual([])
  })

  it('keeps component imports within the same or a lower layer', () => {
    assertPopulation()
    const violations = Object.entries(componentSources).flatMap(([path, source]) => {
      const sourceRank = layerRank.get(path.split('/')[3] ?? '')
      if (sourceRank === undefined) return []
      return importedModules(path, source).flatMap(module => {
        const target = resolvedModule(path, module)
        if (target === null || !target.startsWith('/src/components/')) return []
        const targetRank = layerRank.get(target.split('/')[3] ?? '')
        return targetRank !== undefined && targetRank > sourceRank ? [`${path} -> ${target}`] : []
      })
    })
    expect(violations).toEqual([])
  })

  it('keeps store and IPC imports out of atoms and molecules', () => {
    assertPopulation()
    const violations = Object.entries(componentSources).flatMap(([path, source]) => {
      if (!/^\/src\/components\/(atoms|molecules)\//.test(path)) return []
      return importedModules(path, source).flatMap(module => {
        const target = resolvedModule(path, module)
        if (target === null) return []
        return target.startsWith('/src/stores/') || target.startsWith('/src/api/ipcCommands')
          || target === '/src/types/generated/bindings' ? [`${path} -> ${target}`] : []
      })
    })
    expect(violations).toEqual([])
  })

  it('keeps store-using composables out of atoms and molecules', () => {
    assertPopulation()
    const violations = Object.entries(componentSources).flatMap(([path, source]) => {
      if (!/^\/src\/components\/(atoms|molecules)\//.test(path)) return []
      return importedModules(path, source).flatMap(module => {
        const target = resolvedModule(path, module)
        if (target === null || !target.startsWith('/src/composables/')) return []
        const composable = target.endsWith('.ts') ? target : `${target}.ts`
        return usesStore(composable) ? [`${path} -> ${composable}`] : []
      })
    })
    expect(violations).toEqual([])
  })
})
