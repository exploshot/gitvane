import { posix } from 'node:path'
import ts from 'typescript'
import { describe, expect, it } from 'vitest'
import { parse } from 'vue/compiler-sfc'

const MINIMUM_ORGANISM_POPULATION = 19
const MINIMUM_VIEW_POPULATION = 4
const sources = import.meta.glob<string>(['/src/components/**/*.vue', '/src/App.vue'], {
  query: '?raw', import: 'default', eager: true,
})

const TEMPLATE_ELEMENT_NODE_TYPE = 1

interface TemplateAstNode {
  readonly type: number
  readonly tag?: string
  readonly children?: readonly TemplateAstNode[]
}

function mountedImports(path: string, source: string): string[] {
  const { descriptor, errors } = parse(source, { filename: path })
  expect(errors).toEqual([])
  const imports = new Map<string, string>()
  for (const block of [descriptor.script, descriptor.scriptSetup]) {
    if (block === null) continue
    const script = ts.createSourceFile(path, block.content, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
    for (const statement of script.statements) {
      if (!ts.isImportDeclaration(statement) || !ts.isStringLiteral(statement.moduleSpecifier)) continue
      const name = statement.importClause?.name?.text
      const specifier = statement.moduleSpecifier.text
      if (name === undefined || !specifier.endsWith('.vue')) continue
      const target = specifier.startsWith('@/')
        ? specifier.replace('@/', '/src/') : posix.resolve(posix.dirname(path), specifier)
      expect(sources[target], target).toBeDefined()
      imports.set(name.toLowerCase(), target)
      imports.set(name.replace(/[A-Z]/g, (letter) => `-${letter.toLowerCase()}`).slice(1), target)
    }
  }
  if (descriptor.template === null || descriptor.template.ast === undefined) return []
  const mounted = new Set<string>()
  function visit(node: TemplateAstNode): void {
    if (node.type === TEMPLATE_ELEMENT_NODE_TYPE && node.tag !== undefined) {
      const target = imports.get(node.tag.toLowerCase())
      if (target !== undefined) mounted.add(target)
    }
    for (const child of node.children ?? []) visit(child)
  }
  visit(descriptor.template.ast as unknown as TemplateAstNode)
  return [...mounted]
}

describe('organism reachability', () => {
  it('mounts every organism through a view or its enclosing app shell', () => {
    const paths = Object.keys(sources)
    const organisms = paths.filter((path) => path.startsWith('/src/components/organisms/'))
    const views = paths.filter((path) => path.startsWith('/src/components/views/'))
    expect(organisms.length).toBeGreaterThanOrEqual(MINIMUM_ORGANISM_POPULATION)
    expect(views.length).toBeGreaterThanOrEqual(MINIMUM_VIEW_POPULATION)
    const reachable = new Set<string>()
    function visit(path: string): void {
      if (reachable.has(path)) return
      const source = sources[path]
      expect(source, path).toBeDefined()
      reachable.add(path)
      for (const child of mountedImports(path, source)) visit(child)
    }
    for (const view of views) visit(view)
    visit('/src/App.vue')
    expect(organisms.filter((path) => !reachable.has(path))).toEqual([])
  })

  it('does not count an unused organism import as a mount', () => {
    const targets = mountedImports('/src/components/views/GcUnusedView.vue', `
      <script setup lang="ts">
      import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
      </script>
      <template><div /></template>
    `)
    expect(Object.keys(sources).length).toBeGreaterThanOrEqual(MINIMUM_ORGANISM_POPULATION)
    expect(targets).toEqual([])
  })
})
