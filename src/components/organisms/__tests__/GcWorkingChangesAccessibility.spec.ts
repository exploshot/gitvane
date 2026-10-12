import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, expect, it, vi } from 'vitest'

import GcWorkingChangesLists from '@/components/organisms/GcWorkingChangesLists.vue'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'

const { listDiffFiles } = vi.hoisted(() => ({ listDiffFiles: vi.fn() }))
vi.mock('@/stores/repository', () => ({ useRepositoryStore: () => ({ listDiffFiles }) }))
vi.mock('@/composables/useDiffStatsViewport', () => ({ useDiffStatsViewport: () => ({ refresh: vi.fn() }) }))
enableAutoUnmount(afterEach)

it('keeps each staging action beside an independent native disclosure button', async () => {
  listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
  const mutateFiles = vi.fn()
  const wrapper = mount(GcWorkingChangesLists, { props: {
    repoPath: '/repo', activeComparison: 'workdirToIndex', entries: [diffFile], stats: {}, selectedPath: null,
    loadedFor: { repoPath: '/repo', target: JSON.stringify(['workdirToIndex']) }, target: { kind: 'workdirToIndex' }, query: '', revision: 1, stagingEnabled: true, mutateFiles,
  }, global: { plugins: [createPinia()] } })
  await flushPromises()
  const headings = wrapper.findAll('.changes-heading')
  expect(headings).toHaveLength(2)
  for (const heading of headings) {
    const disclosure = heading.get('button[aria-expanded]')
    const action = heading.get('[data-stage-all], [data-unstage-all]')
    expect(disclosure.find('button').exists()).toBe(false)
    expect(heading.element.contains(disclosure.element)).toBe(true)
    expect(heading.element.contains(action.element)).toBe(true)
    expect(disclosure.element.contains(action.element)).toBe(false)
    const filesId = disclosure.attributes('aria-controls')
    expect(filesId).toBeTruthy()
    const files = wrapper.get(`[id="${filesId}"]`)
    expect(disclosure.attributes('aria-expanded')).toBe('true')
    await disclosure.trigger('click')
    expect(disclosure.attributes('aria-expanded')).toBe('false')
    expect(files.attributes('style')).toContain('display: none')
  }
  expect(mutateFiles).not.toHaveBeenCalled()
})
