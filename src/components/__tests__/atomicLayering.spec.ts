import { posix } from 'node:path'
import ts from 'typescript'
import { describe, expect, it } from 'vitest'
import { parse } from 'vue/compiler-sfc'

const COMPONENT_POPULATION_FLOOR = 150
const componentSources = import.meta.glob<string>('/src/components/{atoms,molecules,organisms,templates,views}/*.vue', {
  query: '?raw', import: 'default', eager: true,
})
const deferredMolecules = new Set([
  '/src/components/molecules/GcReviewCanvasCard.vue',
  '/src/components/molecules/GcReviewNodeCard.vue',
  '/src/components/molecules/GcReviewCommentableDiff.vue',
  '/src/components/molecules/GcStackReviewNavigation.vue',
])
const layerRank = new Map([
  ['atoms', 0], ['molecules', 1], ['organisms', 2], ['templates', 3], ['views', 4],
])

function importedModules(path: string, source: string): string[] {
  const parsed = parse(source, { filename: path })
  expect(parsed.errors, path).toEqual([])
  const scripts = [parsed.descriptor.script?.content, parsed.descriptor.scriptSetup?.content]
    .filter((content): content is string => content !== undefined)
  return scripts.flatMap(script => {
    const tree = ts.createSourceFile(path, script, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
    const modules: string[] = []
    function visit(node: ts.Node): void {
      if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node))
        && node.moduleSpecifier !== undefined && ts.isStringLiteral(node.moduleSpecifier)) {
        modules.push(node.moduleSpecifier.text)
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

describe('atomic component layering', () => {
  it('inspects the populated component directories', () => {
    expect(Object.keys(componentSources).length).toBeGreaterThanOrEqual(COMPONENT_POPULATION_FLOOR)
  })

  it('keeps component imports within the same or a lower layer', () => {
    expect(Object.keys(componentSources).length).toBeGreaterThanOrEqual(COMPONENT_POPULATION_FLOOR)
    const violations = Object.entries(componentSources).flatMap(([path, source]) => {
      const sourceLayer = path.split('/')[3]
      const sourceRank = layerRank.get(sourceLayer ?? '')
      if (sourceRank === undefined) return []
      return importedModules(path, source).flatMap(module => {
        const target = resolvedModule(path, module)
        if (target === null || !target.startsWith('/src/components/')) return []
        const targetLayer = target.split('/')[3]
        const targetRank = layerRank.get(targetLayer ?? '')
        return targetRank !== undefined && targetRank > sourceRank ? [`${path} -> ${target}`] : []
      })
    })
    expect(violations).toEqual([])
  })

  it('keeps store imports out of atoms and owned molecules', () => {
    expect(Object.keys(componentSources).length).toBeGreaterThanOrEqual(COMPONENT_POPULATION_FLOOR)
    const violations = Object.entries(componentSources).flatMap(([path, source]) => {
      if (deferredMolecules.has(path) || !/^\/src\/components\/(atoms|molecules)\//.test(path)) return []
      return importedModules(path, source).flatMap(module => {
        const target = resolvedModule(path, module)
        return target?.startsWith('/src/stores/') === true ? [`${path} -> ${target}`] : []
      })
    })
    expect(violations).toEqual([])
  })
})
