import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import GcMultiplanOverview from '@/components/organisms/GcMultiplanOverview.vue'
import { MULTIPLAN_LOCAL_READER, MULTIPLAN_PRESENTATION_COPY as copy } from '@/constants/multiplanPresentation'
import { MULTIPLAN_REPOSITORY_COPY } from '@/constants/multiplanRepository'
import { multiplanAnalysis, multiplanPr, multiplanQuestion } from '@/tests/support/multiplanFixtures'

enableAutoUnmount(afterEach)

const openRepositoryMock = vi.hoisted(() => vi.fn())
vi.mock('@/stores/openRepository', () => ({
  useOpenRepositoryStore: () => ({ createSession: () => ({ openRepository: openRepositoryMock, opening: ref(false) }) }),
}))

describe('GcMultiplanOverview', () => {
  it('keeps the backend board and top-five order, including unavailable repositories', async () => {
    const analysis = multiplanAnalysis()
    const prs = Array.from({ length: 6 }, (_, index) => multiplanPr({ id: `pr-${index}`, key: `CORE-${index}`, repositoryState: index === 0 ? { kind: 'unavailable', reason: 'missing' } : { kind: 'available' } }))
    analysis.snapshot.prs = prs
    analysis.board = [
      { bucket: 'waiting', prIds: prs.slice(0, 3).map(pr => pr.id) },
      { bucket: 'needsApproval', prIds: prs.slice(3).map(pr => pr.id) },
    ]
    analysis.next = [...prs].reverse().slice(0, 5).map(pr => ({ prId: pr.id, key: pr.key, bucket: 'waiting', reason: { unblockedKeys: ['CHILD-1'], unblockedCount: 4, eligibleDescendantCount: 2, size: 'M', estimatedMinutes: null, contextSwitchCost: 3 } }))
    const wrapper = mount(GcMultiplanOverview, { global: { plugins: [createPinia()] }, props: { analysis } })
    const board = wrapper.get('[data-ui="multiplan.board"]')
    const rows = board.findAll('[data-ui="multiplan.pr-row"]')
    expect(rows).toHaveLength(6)
    expect(rows.map(row => row.attributes('data-pr-id'))).toEqual(prs.map(pr => pr.id))
    const ranked = wrapper.findAll('[data-ranked-pr-id]')
    expect(ranked).toHaveLength(5)
    expect(ranked.map(row => row.attributes('data-ranked-pr-id'))).toEqual(analysis.next.map(item => item.prId))
    expect(board.get('[data-pr-id="pr-0"]').text()).toContain(MULTIPLAN_REPOSITORY_COPY.missing)
    expect(ranked[0]!.text()).toContain('+3')
    expect(ranked[0]!.text()).toContain(copy.minutesUnknown)
    await board.get('[data-pr-id="pr-0"] [data-ui="multiplan.row-action"]').trigger('click')
    expect(wrapper.emitted('open-pr')).toEqual([['pr-0']])
  })

  it('filters only the work queue by key, title, repository and group', async () => {
    const analysis = multiplanAnalysis()
    analysis.snapshot.prs.push(multiplanPr({ id: 'other-pr', key: 'acme/web#2', title: 'Renderer', repositoryId: 'web-repo', repository: { owner: 'acme', name: 'web', localPath: null }, groupId: 'web-group', source: { kind: 'provider', identity: { providerAccountId: 'account-1', repositoryRemoteId: 'remote-1', remotePullRequestId: '2' } } }))
    analysis.snapshot.groups.push({ id: 'web-group', multiplanId: 'multiplan-1', label: 'Interface', order: 1 })
    analysis.board[0]!.prIds.push('other-pr')
    const wrapper = mount(GcMultiplanOverview, { global: { plugins: [createPinia()] }, props: { analysis } })
    const board = wrapper.get('[data-ui="multiplan.board"]')
    expect(board.findAll('[data-pr-id]')).toHaveLength(2)
    const queries = ['CORE-1', 'Core contract', 'Foundation']
    const visibleResults: (string | undefined)[] = []
    for (const query of queries) {
      await wrapper.get('[data-ui="multiplan.search"]').setValue(query)
      const rows = board.findAll('[data-pr-id]')
      expect(rows).toHaveLength(1)
      visibleResults.push(rows[0]!.attributes('data-pr-id'))
      expect(wrapper.get('[data-ui="multiplan.match-count"]').text()).toBe('1 / 2 PRs')
      expect(wrapper.findAll('[data-ranked-pr-id]')).toHaveLength(1)
    }
    expect(visibleResults).toHaveLength(queries.length)
    expect(visibleResults.every(id => id === 'pr-1')).toBe(true)
    await wrapper.get('[data-ui="multiplan.search"]').setValue('acme/web')
    expect(board.findAll('[data-pr-id]').map(row => row.attributes('data-pr-id'))).toEqual(['other-pr'])
    await wrapper.get('[data-ui="multiplan.search"]').setValue('web-repo')
    expect(board.findAll('[data-pr-id]')).toHaveLength(0)
    await wrapper.get('[data-ui="multiplan.search"]').setValue('not present')
    expect(board.findAll('[data-pr-id]')).toHaveLength(0)
    expect(board.text()).toContain(copy.noMatches)
    expect(wrapper.findAll('[data-ranked-pr-id]')).toHaveLength(1)
  })

  it('counts open questions and shows hash-specific changed and read marks', async () => {
    const analysis = multiplanAnalysis()
    analysis.snapshot.questions.push(multiplanQuestion({ id: 'suggestion', state: 'suggested' }), multiplanQuestion({ id: 'answered', state: 'answered' }), multiplanQuestion({ id: 'withdrawn', state: 'withdrawn' }))
    analysis.snapshot.readMarks.push({ prId: 'pr-1', readContentHash: 'old-hash', readBy: MULTIPLAN_LOCAL_READER, readAtMs: 1 })
    const wrapper = mount(GcMultiplanOverview, { global: { plugins: [createPinia()] }, props: { analysis } })
    expect(analysis.snapshot.questions).toHaveLength(4)
    const row = wrapper.get('[data-ui="multiplan.board"] [data-pr-id="pr-1"]')
    expect(row.get('[data-ui="multiplan.read-mark"]').attributes('data-state')).toBe('changed')
    expect(row.get('[data-ui="multiplan.question-count"]').attributes('aria-label')).toBe('1 open questions')
    const next = structuredClone(analysis)
    next.snapshot.readMarks[0]!.readContentHash = next.snapshot.prs[0]!.contentHash
    await wrapper.setProps({ analysis: next })
    expect(row.get('[data-ui="multiplan.read-mark"]').attributes('data-state')).toBe('read')
  })

  it('opens Dependencies explicitly', async () => {
    const wrapper = mount(GcMultiplanOverview, { props: { analysis: multiplanAnalysis() } })
    await wrapper.get('[data-ui="multiplan.open-graph"]').trigger('click')
    expect(wrapper.emitted('open-graph')).toHaveLength(1)
  })

  it('does not treat another reader mark as local read state', () => {
    const analysis = multiplanAnalysis()
    analysis.snapshot.readMarks.push({ prId: 'pr-1', readContentHash: analysis.snapshot.prs[0]!.contentHash, readBy: 'another-reader', readAtMs: 1 })
    const wrapper = mount(GcMultiplanOverview, { global: { plugins: [createPinia()] }, props: { analysis } })
    const rows = wrapper.get('[data-ui="multiplan.board"]').findAll('[data-pr-id]')
    expect(rows).toHaveLength(1)
    expect(rows[0]!.get('[data-ui="multiplan.read-mark"]').attributes('data-state')).toBe('unread')
  })

  it('filters the work queue by the shared query model', async () => {
    const analysis = multiplanAnalysis()
    const wrapper = mount(GcMultiplanOverview, { global: { plugins: [createPinia()] }, props: { analysis, query: 'no-such-pr' } })
    expect(wrapper.findAll('[data-ui="multiplan.board"] [data-pr-id]')).toHaveLength(0)
    await wrapper.get('[data-ui="multiplan.search"]').setValue('CORE')
    expect(wrapper.emitted('update:query')).toEqual([['CORE']])
  })
})
