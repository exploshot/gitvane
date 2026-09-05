import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcDiffHunk from '@/components/molecules/GcDiffHunk.vue'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import RepositoryView from '@/components/views/RepositoryView.vue'
import { DIFF_COPY, DIFF_TARGET_KINDS } from '@/constants/diff'
import { useRepositoryStore } from '@/stores/repository'

const { getDiff } = vi.hoisted(() => ({ getDiff: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getDiff } }))
enableAutoUnmount(afterEach)

beforeEach(() => { getDiff.mockReset() })

function mountViewer() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcDiffViewer, { global: { plugins: [pinia] } })
  return { store, wrapper }
}

describe('GcDiffViewer', () => {
  it.each(DIFF_TARGET_KINDS)('selects and renders %s through getDiff', async (kind) => {
    getDiff.mockResolvedValue({ status: 'ok', data: [diffFile] })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    const options = wrapper.findAll('option')
    expect(options.length).toBeGreaterThan(0)
    expect(options.map((option) => option.attributes('value'))).toEqual(DIFF_TARGET_KINDS)
    await wrapper.get('select').setValue(kind)
    if (kind === 'treeToTree') {
      const inputs = wrapper.findAll('input')
      expect(inputs).toHaveLength(2)
      await inputs[0].setValue('old-sha')
      await inputs[1].setValue('new-sha')
    }
    await wrapper.get('button').trigger('click')
    await flushPromises()
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(getDiff).toHaveBeenCalledWith('/repo', kind === 'treeToTree'
      ? { kind, old_sha: 'old-sha', new_sha: 'new-sha' } : { kind })
    const hunks = wrapper.findAllComponents(GcDiffHunk)
    expect(hunks.length).toBeGreaterThan(0)
    expect(hunks).toHaveLength(diffFile.hunks.length)
    expect(wrapper.text()).toContain(diffFile.newPath)
    expect(wrapper.text()).toContain('removed')
  })

  it('renders a typed IPC failure distinctly from an empty diff', async () => {
    const error = { code: 'diff', message: 'Cannot resolve revision' }
    getDiff.mockResolvedValue({ status: 'error', error })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[role="alert"]').text()).toContain(error.code)
    expect(wrapper.get('[role="alert"]').text()).toContain(error.message)
    expect(wrapper.find('[data-diff-empty]').exists()).toBe(false)
  })

  it('renders an empty successful comparison distinctly from an error', async () => {
    getDiff.mockResolvedValue({ status: 'ok', data: [] })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-diff-empty]').text()).toBe(DIFF_COPY.empty)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('shows an explicit binary notice instead of hunks or an empty state', async () => {
    getDiff.mockResolvedValue({ status: 'ok', data: [{ ...diffFile, binary: true, hunks: [] }] })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(wrapper.find('article').exists()).toBe(true)
    expect(wrapper.get('[data-diff-binary]').text()).toBe(DIFF_COPY.binary)
    expect(wrapper.findComponent(GcDiffHunk).exists()).toBe(false)
    expect(wrapper.find('[data-diff-empty]').exists()).toBe(false)
  })

  it('starts idle with loading disabled until a repository is open', () => {
    const { wrapper } = mountViewer()
    expect(wrapper.text()).toContain(DIFF_COPY.idle)
    expect(wrapper.get('button').attributes('disabled')).toBeDefined()
  })

  it('clears rendered files while a refreshed diff is loading', async () => {
    let resolve!: (value: unknown) => void
    getDiff.mockResolvedValueOnce({ status: 'ok', data: [diffFile] })
      .mockReturnValueOnce(new Promise((done) => { resolve = done }))
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(wrapper.findAll('article').length).toBeGreaterThan(0)
    const request = store.loadDiff()
    await nextTick()
    expect(wrapper.get('[role="status"]').text()).toBe(DIFF_COPY.loading)
    expect(wrapper.findAll('article')).toHaveLength(0)
    resolve({ status: 'ok', data: [] })
    await request
  })

  it('renders metadata-only files without labelling the comparison empty', async () => {
    getDiff.mockResolvedValue({ status: 'ok', data: [{ ...diffFile, hunks: [] }] })
    const { store, wrapper } = mountViewer()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(wrapper.get('article').text()).toContain(DIFF_COPY.noHunks)
    expect(wrapper.find('[data-diff-empty]').exists()).toBe(false)
  })

  it('mounts the diff alongside repository status', () => {
    const wrapper = mount(RepositoryView, {
      global: { plugins: [createPinia()], stubs: { GcCommitGraphList: true, GcRepositoryStatusPanel: true } },
    })
    expect(wrapper.findComponent(GcDiffViewer).exists()).toBe(true)
    expect(wrapper.findComponent({ name: 'GcRepositoryStatusPanel' }).exists()).toBe(true)
  })
})
