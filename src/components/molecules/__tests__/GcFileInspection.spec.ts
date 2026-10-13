import { useMessagesStore } from '@/stores/messages'
import { flushPromises, mount } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import GcFileInspection from '@/components/organisms/GcFileInspection.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { useToastStore } from '@/stores/toasts'

const commands = vi.hoisted(() => ({
  getFileHistory: vi.fn(),
  getFileBlame: vi.fn(),
  getDiffFile: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const selected = { repoPath: '/repo', path: 'new.txt', revision: 'revision' }

describe('GcFileInspection', () => {
  beforeEach(() => { vi.clearAllMocks(); setActivePinia(createPinia()) })

  it('opens a rename history entry using its commit and historical path', async () => {
    commands.getFileHistory.mockResolvedValue({ status: 'ok', data: [{
      sha: '1234567890', path: 'old.txt', previousPath: null,
      parentSha: null, summary: 'created', timestamp: 100,
    }] })
    commands.getDiffFile.mockResolvedValue({ status: 'ok', data: { hunks: [] } })
    const wrapper = mount(GcFileInspection, { props: selected, global: { stubs: { GcCommitDiffPreview: true } } })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    expect(commands.getFileHistory).toHaveBeenCalledWith('/repo', 'new.txt', 'revision')
    await wrapper.findAll('button').find(button => button.text() === 'created')?.trigger('click')
    await flushPromises()
    expect(commands.getDiffFile).toHaveBeenCalledWith('/repo', { kind: 'emptyTreeToTree', newSha: '1234567890' }, 'old.txt', null)
  })

  it('opens blame at a line parent and navigates to its commit', async () => {
    commands.getFileBlame.mockResolvedValue({ status: 'ok', data: {
      revision: 'revision', path: 'new.txt', lines: [{ number: 1, content: 'line', sha: '1234567890',
        originalPath: 'new.txt', originalLine: 1, timestamp: 100, summary: 'changed', parentSha: 'parent', parentPath: 'old.txt' }],
    } })
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'Blame')?.trigger('click')
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === '12345678')?.trigger('click')
    expect(wrapper.emitted('navigate')).toEqual([['1234567890']])
    await wrapper.findAll('button').find(button => button.text() === 'Blame before this change')?.trigger('click')
    await flushPromises()
    expect(commands.getFileBlame).toHaveBeenLastCalledWith('/repo', 'old.txt', 'parent')
  })

  it('keeps native titles off the blame tooltip trigger and its button ancestors', async () => {
    commands.getFileBlame.mockResolvedValue({ status: 'ok', data: {
      revision: 'revision', path: 'new.txt', lines: [{ number: 1, content: 'line', sha: '1234567890',
        originalPath: 'new.txt', originalLine: 1, timestamp: 100, summary: 'changed', parentSha: null, parentPath: null }],
    } })
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'Blame')?.trigger('click')
    await flushPromises()
    const button = wrapper.findAll('button').find(candidate => candidate.text() === '12345678')
    expect(button).toBeDefined()
    if (button === undefined) return
    const trigger = button.findComponent(GcTooltip).get('span').element
    let ancestor: Element | null = trigger
    while (ancestor !== null && ancestor !== button.element) {
      expect(ancestor.hasAttribute('title')).toBe(false)
      ancestor = ancestor.parentElement
    }
    expect(ancestor).toBe(button.element)
    expect(button.element.hasAttribute('title')).toBe(false)
  })

  it('shows an unavailable state when the repository disappears', async () => {
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.setProps({ repoPath: null })
    await wrapper.findAll('button').find(button => button.text() === 'Blame')?.trigger('click')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'File inspection is unavailable.')).toBe(true)
    expect(wrapper.text()).not.toContain('File inspection is unavailable.')
    expect(commands.getFileBlame).not.toHaveBeenCalled()
  })

  it('publishes a failed history read once without an inline error', async () => {
    commands.getFileHistory.mockResolvedValue({ status: 'error', error: { message: 'history failed' } })
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await flushPromises()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('history failed')
    expect(useToastStore().items).toEqual([expect.objectContaining({ details: 'history failed' })])
    expect(useMessagesStore().items).toEqual([expect.objectContaining({ detail: 'history failed' })])
  })

  it('discards a history response after the repository changes', async () => {
    let finish: (value: unknown) => void = vi.fn()
    commands.getFileHistory.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const wrapper = mount(GcFileInspection, { props: selected })
    await wrapper.findAll('button').find(button => button.text() === 'File history')?.trigger('click')
    await wrapper.setProps({ repoPath: '/another' })
    finish({ status: 'ok', data: [{ sha: '1234567890', path: 'old.txt', summary: 'stale', timestamp: 100 }] })
    await flushPromises()
    expect(wrapper.text()).not.toContain('stale')
  })
})
