import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcReleaseView from '@/components/organisms/GcReleaseView.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import { RELEASE_COPY, RELEASE_EXPORT_FILENAME } from '@/constants/releases'
import { useReleasesStore } from '@/stores/releases'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({ getChangelog: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const REPO = '/repos/release'
const TAGS = ['v1', 'v2']
const report = {
  fromRef: 'v1', toRef: 'v2', markdown: '# v1..v2\n\n## feat (ui)\n\n- Release view [NGG-1702]\n',
  breakingChanges: [{ oid: 'a', subject: 'Release view', breaking: true, breakingNote: 'old view removed', ticketKeys: ['NGG-1702'] }],
  groups: [{ kind: 'feat', scope: 'ui', commits: [{ oid: 'a', subject: 'Release view', breaking: true, breakingNote: 'old view removed', ticketKeys: ['NGG-1702'] }] }],
}

function mountView(repoPath: string | null = REPO, tags = TAGS) {
  return mount(GcReleaseView, {
    props: { open: true, repoPath, tags },
    global: { plugins: [createPinia()], stubs: { teleport: true } },
  })
}

beforeEach(() => { commands.getChangelog.mockReset() })
afterEach(() => { vi.restoreAllMocks(); Reflect.deleteProperty(URL, 'createObjectURL'); Reflect.deleteProperty(URL, 'revokeObjectURL') })

describe('GcReleaseView', () => {
  it('loads a tag pair through IPC and copies its Markdown', async () => {
    commands.getChangelog.mockResolvedValue({ status: 'ok', data: report })
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    const wrapper = mountView()
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    expect(commands.getChangelog).toHaveBeenCalledWith(REPO, 'v1', 'v2')
    expect(wrapper.get('[data-ui="release-breaking"]').text()).toContain('Release view')
    expect(wrapper.get('[data-ui="release-group"]').text()).toContain('NGG-1702')
    expect(wrapper.findComponent(GcIssueText).exists()).toBe(true)
    await wrapper.get('[data-ui="release-copy"]').trigger('click')
    expect(writeText).toHaveBeenCalledWith(report.markdown)
  })

  it('reads the selected tag pair', async () => {
    commands.getChangelog.mockResolvedValue({ status: 'ok', data: { ...report, fromRef: 'v0', toRef: 'v1' } })
    const wrapper = mountView(REPO, ['v0', 'v1', 'v2'])
    await wrapper.get('[data-ui="release-from"]').setValue('v0')
    await wrapper.get('[data-ui="release-to"]').setValue('v1')
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    expect(commands.getChangelog).toHaveBeenCalledWith(REPO, 'v0', 'v1')
  })

  it('defaults to the newest numeric tag pair regardless of lexical tag order', async () => {
    commands.getChangelog.mockResolvedValue({ status: 'ok', data: { ...report, fromRef: 'v2', toRef: 'v10' } })
    const wrapper = mountView(REPO, ['v1', 'v10', 'v2'])
    expect((wrapper.get('[data-ui="release-from"]').element as HTMLSelectElement).value).toBe('v2')
    expect((wrapper.get('[data-ui="release-to"]').element as HTMLSelectElement).value).toBe('v10')
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    expect(commands.getChangelog).toHaveBeenCalledWith(REPO, 'v2', 'v10')
  })

  it('orders prerelease tags before the corresponding final tag', async () => {
    commands.getChangelog.mockResolvedValue({ status: 'ok', data: { ...report, fromRef: 'v2.0-rc1', toRef: 'v2.0' } })
    const wrapper = mountView(REPO, ['v2.0', 'v1.9', 'v2.0-rc1'])
    expect((wrapper.get('[data-ui="release-from"]').element as HTMLSelectElement).value).toBe('v2.0-rc1')
    expect((wrapper.get('[data-ui="release-to"]').element as HTMLSelectElement).value).toBe('v2.0')
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    expect(commands.getChangelog).toHaveBeenCalledWith(REPO, 'v2.0-rc1', 'v2.0')
  })

  it('exports the same Markdown as a file', async () => {
    commands.getChangelog.mockResolvedValue({ status: 'ok', data: report })
    const createObjectURL = vi.fn().mockReturnValue('blob:release')
    const revokeObjectURL = vi.fn()
    Object.defineProperty(URL, 'createObjectURL', { configurable: true, value: createObjectURL })
    Object.defineProperty(URL, 'revokeObjectURL', { configurable: true, value: revokeObjectURL })
    let filename: string | null = null
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) { filename = this.download })
    const wrapper = mountView()
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="release-export"]').trigger('click')
    expect(createObjectURL).toHaveBeenCalledOnce()
    expect(click).toHaveBeenCalledOnce()
    expect(filename).toBe(RELEASE_EXPORT_FILENAME)
    expect(revokeObjectURL).toHaveBeenCalledWith('blob:release')
    expect(wrapper.find('[data-ui="release-action-unavailable"]').exists()).toBe(false)
  })

  it('shows a typed unavailable state when the repository read fails', async () => {
    commands.getChangelog.mockResolvedValue({ status: 'error', error: { code: 'repository_unavailable', message: 'missing' } })
    const wrapper = mountView()
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="release-unavailable"]').exists()).toBe(false)
    const failures = useMessagesStore().items.filter(item => item.text === RELEASE_COPY.unavailable)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.key).toBe(JSON.stringify(['release', REPO, 'v1', 'v2', RELEASE_COPY.unavailable]))
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="release-group"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="release-copy"]').exists()).toBe(false)
  })

  it('rejects a response for another tag pair', async () => {
    commands.getChangelog.mockResolvedValue({ status: 'ok', data: { ...report, fromRef: 'another' } })
    const wrapper = mountView()
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="release-unavailable"]').exists()).toBe(false)
    const failures = useMessagesStore().items.filter(item => item.text === RELEASE_COPY.unavailable)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="release-group"]').exists()).toBe(false)
  })

  it('discards an older tag pair when the repository changes', async () => {
    let resolveRead: ((value: { status: 'ok'; data: typeof report }) => void) | undefined
    commands.getChangelog.mockImplementation(() => new Promise(resolve => { resolveRead = resolve }))
    const wrapper = mountView()
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await wrapper.setProps({ repoPath: '/repos/other' })
    resolveRead?.({ status: 'ok', data: report })
    await flushPromises()
    expect(wrapper.find('[data-ui="release-group"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="release-unavailable"]').exists()).toBe(false)
  })

  it('does not publish a pending read failure after the full view unmounts', async () => {
    let finishRead: ((value: { status: 'error'; error: { code: string; message: string } }) => void) | undefined
    commands.getChangelog.mockImplementationOnce(() => new Promise(resolve => { finishRead = resolve }))
    const wrapper = mountView()
    const load = vi.spyOn(useReleasesStore(), 'loadChangelog')
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    wrapper.unmount()
    finishRead?.({ status: 'error', error: { code: 'ipc', message: 'late failure' } })
    await flushPromises()
    expect(load).toHaveBeenCalledOnce()
    expect(commands.getChangelog).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps the release action unavailable without two tags', () => {
    const wrapper = mountView(REPO, ['v1'])
    expect(wrapper.get('[data-ui="release-load"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="release-no-tags"]').text()).toBe(RELEASE_COPY.noTags)
  })

  it('publishes one missing-repository failure through the enabled load action', async () => {
    const wrapper = mountView(null)
    expect(wrapper.find('[data-ui="release-unavailable"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="release-load"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    expect(commands.getChangelog).not.toHaveBeenCalled()
    const failures = useMessagesStore().items.filter(item => item.text === RELEASE_COPY.unavailable)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })

  it.each([{ tags: [] as string[] }, { tags: ['v1'] }])('publishes a missing repository with $tags tags through the load action', async ({ tags }) => {
    const wrapper = mountView(null, tags)
    expect(wrapper.get('[data-ui="release-no-tags"]').text()).toBe(RELEASE_COPY.noTags)
    expect(wrapper.get('[data-ui="release-load"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="release-load"]').trigger('click')
    await flushPromises()
    expect(commands.getChangelog).not.toHaveBeenCalled()
    const failures = useMessagesStore().items.filter(item => item.text === RELEASE_COPY.unavailable)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })
})
