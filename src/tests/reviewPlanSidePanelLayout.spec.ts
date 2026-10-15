import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { parse as parseCss } from 'postcss'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import { getOwnershipGaps } from '@/api/ownershipGaps'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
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
    expect(plan.files.length).toBeGreaterThan(0)
    expect(wrapper.get('.review-analysis-panel').find('.review-stack-list').exists()).toBe(true)
    expect(wrapper.findAll('.review-analysis-stack-group').length).toBeGreaterThan(0)
    expect(wrapper.findAll('[data-review-analysis-file]')).toHaveLength(plan.files.length)
    expect(wrapper.findAll('.review-stack-files')).toHaveLength(0)
    const rail = 'src/components/organisms/GcReviewStackRail.vue'
    expect(declarations(rail, '.review-stack-list')['overflow-y']).toBeUndefined()
    expect(declarations(rail, '.review-stack-list--virtual')['overflow-y']).toBe('auto')
  })

  it('pads the absent CODEOWNERS hint with section spacing and muted body text', async () => {
    vi.mocked(getOwnershipGaps).mockResolvedValueOnce({ state: 'absent' })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: plan, density: '1x', selectedStackId: 'stack', repositoryPath: '/repository',
    } })
    await flushPromises()
    const status = wrapper.get('.review-analysis-panel').get('.review-analysis-inline-hint')
    expect(status.attributes('role')).toBe('status')
    expect(status.text()).toBe(REVIEW_ANALYSIS_COPY.ownersAbsent)
    const hint = declarations('src/components/molecules/GcOwnershipGaps.vue', '.review-analysis-inline-hint')
    expect(hint.margin).toBe('0')
    expect(hint.padding).toBe('var(--gc-size-10) var(--gc-size-12)')
    expect(hint.color).toBe('var(--gc-tx3)')
    expect(hint['font-size']).toBe('var(--gc-size-11)')
    wrapper.unmount()
  })

  it('wraps the plan heading and uses two lines for each shared file row', () => {
    const wrapper = panel()
    const rows = wrapper.findAll('.review-plan-file-row')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(plan.files.length)
    expect(rows[0]!.get('.review-plan-file-directory').text()).toBe('src/')
    expect(rows[0]!.get('.review-plan-file-basename').text()).toBe('file.ts')
    expect(rows[0]!.findAll('input[type="checkbox"]')).toHaveLength(1)
    const source = 'src/components/organisms/GcReviewPlanFileRow.vue'
    expect(declarations(source, '.review-plan-file-row')['grid-template-columns']).toBe('auto minmax(0, 1fr) auto')
    expect(declarations(source, '.review-plan-file-meta')['grid-row']).toBe('2')
    expect(declarations(source, '.review-plan-file-meta')['flex-wrap']).toBe('wrap')
    expect(declarations(source, '.review-plan-file-directory')['min-width']).toBe('0')
    expect(wrapper.get('.review-analysis-identity').get('h2').find('span.whitespace-normal').exists()).toBe(true)
  })
})
