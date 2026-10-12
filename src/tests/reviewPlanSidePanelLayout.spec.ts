import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { parse as parseCss } from 'postcss'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'

vi.mock('@/api/ownershipGaps', () => ({
  getOwnershipGaps: vi.fn(async () => ({ state: 'unavailable', reason: 'unavailable' })),
}))

const plan = reviewAnalysis({
  scope: { providerKind: 'gitHub', providerAccountId: 'account', providerRepositoryId: 'repository',
    pullRequestId: 'request', baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40) },
  intent: 'Review the file', summary: 'Review the file', confidence: null,
  stacks: [{ id: 'stack', title: 'Stack', explanation: 'Review the file', fileIds: ['file'] }],
  files: [{ id: 'file', path: 'src/file.ts', previousPath: null, reviewPriority: 'primary',
    changeKind: 'runtime', explanation: 'Review the file', lineCoverage: { kind: 'complete' }, sectionTree: null }],
  fileTree: [{ stackId: 'stack', tree: { branches: [] } }],
})

beforeEach(() => setActivePinia(createPinia()))

function panel() {
  return mount(GcReviewAnalysisPanel, { props: { analysis: plan, density: '1x', selectedStackId: 'stack' } })
}

function declarations(path: string, selector: string): Record<string, string> {
  const source = readFileSync(resolve(path), 'utf8')
  const styles = /<style scoped>([\s\S]*?)<\/style>/.exec(source)?.[1]
  if (styles === undefined) throw new Error(`Missing scoped styles in ${path}`)
  const stylesheet = parseCss(styles)
  const matches: Record<string, string>[] = []
  stylesheet.walkRules(rule => {
    if (!rule.selector.split(',').some(part => part.trim() === selector) || rule.parent !== stylesheet) return
    const values: Record<string, string> = {}
    rule.walkDecls(declaration => { values[declaration.prop] = declaration.value })
    matches.push(values)
  })
  expect(matches.length).toBeGreaterThan(0)
  expect(matches).toHaveLength(1)
  return matches[0]!
}

describe('review plan side panel layout', () => {
  it('bounds the panel to its workspace and scrolls the full route', () => {
    const wrapper = panel()
    expect(wrapper.get('.review-analysis-panel').find('.review-analysis-route').exists()).toBe(true)
    expect(wrapper.get('.review-analysis-panel').find('.review-analysis-files').exists()).toBe(true)
    const panelPath = 'src/components/organisms/GcReviewAnalysisPanel.vue'
    const workspace = 'src/components/organisms/GcReviewWorkspaceContent.vue'
    expect(declarations(workspace, '.review-workspace-main')['min-height']).toBe('0')
    expect(declarations(panelPath, '.review-analysis-panel').height).toBe('100%')
    expect(declarations(panelPath, '.review-analysis-panel')['max-height']).toBe('100dvh')
    expect(declarations(panelPath, '.review-analysis-panel')['min-height']).toBe('0')
    expect(declarations(panelPath, '.review-analysis-panel')['overflow-y']).toBe('auto')
    expect(declarations(panelPath, '.review-analysis-panel > *').flex).toBe('none')
    expect(declarations(panelPath, '.review-analysis-files')['overflow-y']).toBeUndefined()
    expect(declarations(panelPath, '.review-analysis-files--virtual')['overflow-y']).toBe('auto')
  })

  it('leaves normal rail content in the panel body and bounds virtual lists', () => {
    const wrapper = panel()
    expect(wrapper.get('.review-analysis-panel').find('.review-stack-list').exists()).toBe(true)
    expect(wrapper.get('.review-stack-files').get('.review-stack-file-directory').text()).toBe('src')
    const rail = 'src/components/organisms/GcReviewStackRail.vue'
    expect(declarations(rail, '.review-stack-list')['overflow-y']).toBeUndefined()
    expect(declarations(rail, '.review-stack-list--virtual')['overflow-y']).toBe('auto')
    expect(declarations(rail, '.review-stack-files')['overflow-y']).toBeUndefined()
    expect(declarations(rail, '.review-stack-files--virtual')['overflow-y']).toBe('auto')
  })

  it('pads the unavailable hint with section spacing and muted body text', () => {
    const wrapper = panel()
    expect(wrapper.get('.review-analysis-panel').get('.review-analysis-inline-hint').attributes('role')).toBe('status')
    const hint = declarations('src/components/molecules/GcOwnershipGaps.vue', '.review-analysis-inline-hint')
    expect(hint.padding).toBe('var(--gc-size-10) var(--gc-size-12)')
    expect(hint.color).toBe('var(--gc-tx3)')
    expect(hint['font-size']).toBe('var(--gc-size-11)')
  })

  it('shrinks directory text before the basename', () => {
    const wrapper = panel()
    expect(wrapper.get('.review-stack-file-directory').text()).toBe('src')
    expect(wrapper.get('.review-stack-file-basename').text()).toBe('file.ts')
    const rail = 'src/components/organisms/GcReviewStackRail.vue'
    const directory = declarations(rail, '.review-stack-file-directory')
    const basename = declarations(rail, '.review-stack-file-basename')
    expect(directory.flex).toBe('0 1 auto')
    expect(directory['min-width']).toBe('0')
    expect(basename.flex).toBe('none')
    expect(basename['max-width']).toBe('100%')
  })
})
