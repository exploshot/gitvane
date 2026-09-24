import { posix } from 'node:path'
import ts from 'typescript'
import { describe, expect, it } from 'vitest'
import { parse } from 'vue/compiler-sfc'

const sources = import.meta.glob<string>([
  '/src/**/*.{vue,ts,tsx,js,jsx}',
  '!/src/components/__tests__/componentInventory.spec.ts',
], { query: '?raw', import: 'default', eager: true })
const views = import.meta.glob('/src/components/views/*.vue')

function importSpecifiers(path: string, source: string): string[] {
  const scripts = path.endsWith('.vue')
    ? (() => {
        const { descriptor, errors } = parse(source, { filename: path })
        expect(errors, path).toEqual([])
        return [descriptor.script?.content, descriptor.scriptSetup?.content].filter((text): text is string => text !== undefined)
      })()
    : [source]
  const specifiers: string[] = []
  for (const script of scripts) {
    const tree = ts.createSourceFile(path, script, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    function visit(node: ts.Node): void {
      if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) && node.moduleSpecifier !== undefined && ts.isStringLiteral(node.moduleSpecifier)) {
        specifiers.push(node.moduleSpecifier.text)
      }
      if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
        const argument = node.arguments[0]
        if (argument !== undefined && ts.isStringLiteral(argument)) specifiers.push(argument.text)
      }
      ts.forEachChild(node, visit)
    }
    visit(tree)
  }
  return specifiers
}

function importedComponent(path: string, specifier: string): string | null {
  if (!specifier.endsWith('.vue')) return null
  if (specifier.startsWith('@/')) return `/src/${specifier.slice(2)}`
  if (specifier.startsWith('/src/')) return specifier
  if (specifier.startsWith('.')) return posix.resolve(posix.dirname(path), specifier)
  return null
}

function unimportedComponents(entries: Record<string, string>): string[] {
  const components = Object.keys(entries).filter(path => path.startsWith('/src/components/') && path.endsWith('.vue'))
  const imported = new Set<string>()
  for (const [path, source] of Object.entries(entries)) {
    for (const specifier of importSpecifiers(path, source)) {
      const target = importedComponent(path, specifier)
      if (target !== null && target !== path) imported.add(target)
    }
  }
  return components.filter(path => !imported.has(path))
}

describe('component inventory', () => {
  it('gives every component an importer in source, router, or QA harness', () => {
    const componentCount = Object.keys(sources).filter(path => path.startsWith('/src/components/') && path.endsWith('.vue')).length
    const viewCount = Object.keys(views).length
    expect(viewCount).toBeGreaterThan(0)
    expect(componentCount).toBeGreaterThan(viewCount)
    expect(unimportedComponents(sources)).toEqual([])
  })

  it('detects an orphan component', () => {
    const fixture = {
      '/src/components/atoms/GcUsed.vue': '<template><span /></template>',
      '/src/components/atoms/GcDynamic.vue': '<template><span /></template>',
      '/src/components/atoms/GcHarness.vue': '<template><span /></template>',
      '/src/components/atoms/GcOrphan.vue': '<template><span /></template>',
      '/src/App.vue': "<script setup lang=\"ts\">import GcUsed from '@/components/atoms/GcUsed.vue'</script>",
      '/src/router.ts': "export const route = () => import('./components/atoms/GcDynamic.vue')",
      '/src/tests/harness/mountApp.ts': "import GcHarness from '../../components/atoms/GcHarness.vue'",
    }
    expect(Object.keys(fixture).length).toBeGreaterThan(0)
    expect(unimportedComponents(fixture)).toEqual(['/src/components/atoms/GcOrphan.vue'])
  })
})
