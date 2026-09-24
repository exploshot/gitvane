import { describe, expect, it } from 'vitest'
import { sourceComponents } from '../../tests/support/componentImports'

const sources = import.meta.glob<string>([
  '/src/**/*.{vue,ts,tsx,js,jsx}',
  '!/src/**/__tests__/**',
  '!/src/**/*.spec.{ts,tsx,js,jsx}',
  '!/src/**/*.test.{ts,tsx,js,jsx}',
  '!/src/**/*.{spec,test}.vue',
], { query: '?raw', import: 'default', eager: true })
const views = import.meta.glob('/src/components/views/*.vue')

function isTestSource(path: string): boolean {
  return path.includes('/__tests__/') || /\.(?:spec|test)\.(?:[jt]sx?|vue)$/.test(path)
}

function unimportedComponents(entries: Record<string, string>): string[] {
  const components = Object.keys(entries).filter(path => path.startsWith('/src/components/') && path.endsWith('.vue'))
  const imported = new Set<string>()
  for (const [path, source] of Object.entries(entries)) {
    if (isTestSource(path)) continue
    for (const { target } of sourceComponents(path, source).imports) {
      if (target !== path) imported.add(target)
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

  it('does not count imports from test sources', () => {
    const fixture = {
      '/src/components/atoms/GcSpecOnly.vue': '<template><span /></template>',
      '/src/components/atoms/GcTestOnly.vue': '<template><span /></template>',
      '/src/components/atoms/GcDirectoryOnly.vue': '<template><span /></template>',
      '/src/components/atoms/GcVueSpecOnly.vue': '<template><span /></template>',
      '/src/tests/GcSpecOnly.spec.ts': "import GcSpecOnly from '../components/atoms/GcSpecOnly.vue'",
      '/src/tests/GcTestOnly.test.ts': "import GcTestOnly from '../components/atoms/GcTestOnly.vue'",
      '/src/components/atoms/__tests__/fixture.ts': "import GcDirectoryOnly from '../GcDirectoryOnly.vue'",
      '/src/tests/GcVueSpec.spec.vue': "<script setup lang=\"ts\">import GcVueSpecOnly from '../components/atoms/GcVueSpecOnly.vue'</script>",
    }
    expect(Object.keys(fixture).filter(path => path.endsWith('.vue')).length).toBeGreaterThan(1)
    expect(unimportedComponents(fixture)).toEqual([
      '/src/components/atoms/GcSpecOnly.vue',
      '/src/components/atoms/GcTestOnly.vue',
      '/src/components/atoms/GcDirectoryOnly.vue',
      '/src/components/atoms/GcVueSpecOnly.vue',
    ])
  })
})
