import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcMessages from '@/components/organisms/GcMessages.vue'
import { PROVIDER_COPY } from '@/constants/providers'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { SETTINGS_COPY, SETTINGS_TOAST_KEYS } from '@/constants/settings'
import { useMessagesStore } from '@/stores/messages'
import { useSettingsStore } from '@/stores/settings'
import { useWorkspaceStore } from '@/stores/workspace'

enableAutoUnmount(afterEach)
afterEach(() => vi.unstubAllGlobals())

it('shows a provider failure title without trailing punctuation', async () => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  messages.add({ key: 'provider-failure', severity: 'error', source: PROVIDER_COPY.operationFailedTitle,
    text: PROVIDER_COPY.operationFailed })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const title = document.body.querySelector<HTMLElement>('[data-ui="messages.item"] .font-semibold')
  expect(title?.textContent).toBe(PROVIDER_COPY.operationFailedTitle)
  expect(title?.textContent?.endsWith('.')).toBe(false)
})

it('shows a typed metadata message under its owning repository tab without a Debug cause', async () => {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  workspace.openRepositoryTab('/repos/qwertycoin')
  workspace.openRepositoryTab('/repos/sample-repo')
  useMessagesStore(pinia).add({ key: 'stack:background', severity: 'error', source: 'Stacks',
    failure: { kind: 'stack', code: 'repository_metadata_changed', repository: '/repos/qwertycoin' },
    text: 'validation rejected input: repository metadata changed: RegisteredWorktreeCommonIdentity' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const entry = document.body.querySelector<HTMLElement>('[data-ui="messages.item"]')
  expect(entry?.querySelector('.font-semibold')?.textContent).toBe('Stacks · qwertycoin')
  expect(entry?.textContent).toContain('The repository changed on disk; reopen it.')
  expect(entry?.textContent).not.toContain('RegisteredWorktreeCommonIdentity')
  expect(workspace.activeTab?.repoPath).toBe('/repos/sample-repo')
})

it('groups identical Worktrees rows while each repository failure retains its identity', async () => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  const retry = vi.fn(async () => {})
  const input = { severity: 'error' as const, source: WORKTREE_COPY.heading,
    text: 'The repository changed on disk; reopen it.',
    action: { label: WORKTREE_COPY.refresh, run: retry } }
  for (const [repository, subject] of [['/first', 'sidebar'], ['/first', 'manager'], ['/second', 'sidebar']] as const) {
    messages.add({ ...input, key: `${repository}:${subject}`,
      identity: { kind: 'worktree-inspection', subject: `${repository}:${subject}` },
      failure: { kind: 'worktree-inspection', code: 'repository_metadata_changed', repository } })
  }
  expect(messages.items).toHaveLength(3)
  expect(messages.unread.error).toBe(2)
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  expect(wrapper.get('[data-ui="messages.badge"]').text()).toBe('2')
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  expect(document.body.querySelectorAll('[data-ui="messages.item"]')).toHaveLength(2)
  expect(document.body.textContent).toContain('2×')
  document.body.querySelectorAll<HTMLElement>('[data-ui="messages.item"]')[1]
    ?.querySelector<HTMLButtonElement>('[data-ui="messages.action"]')?.click()
  await flushPromises()
  expect(retry).toHaveBeenCalledOnce()
  messages.dismissIdentity({ kind: 'worktree-inspection', subject: '/first:sidebar' },
    { kind: 'worktree-inspection', repository: '/first' })
  await nextTick()
  expect(messages.items).toHaveLength(2)
  expect(document.body.querySelectorAll('[data-ui="messages.item"]')).toHaveLength(2)
  expect(document.body.textContent).not.toContain('2×')
})

it('keeps inspection recovery separate from a lazy Worktrees failure', async () => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  const retry = vi.fn(async () => {})
  const text = 'The repository changed on disk; reopen it.'
  messages.add({ key: 'inspection', identity: { kind: 'worktree-inspection', subject: '/repo:/worktree' },
    failure: { kind: 'worktree-inspection', code: 'repository_metadata_changed', repository: '/repo' },
    severity: 'error', source: WORKTREE_COPY.heading, text,
    action: { label: WORKTREE_COPY.refresh, run: retry } })
  messages.add({ key: 'lazy', failure: { kind: 'worktree-status', code: 'repository_metadata_changed', repository: '/repo' },
    severity: 'error', source: WORKTREE_COPY.heading, text })
  expect(messages.items).toHaveLength(2)
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  expect(wrapper.get('[data-ui="messages.badge"]').text()).toBe('2')
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  expect(document.body.querySelectorAll('[data-ui="messages.item"]')).toHaveLength(2)
  const action = document.body.querySelector<HTMLButtonElement>('[data-ui="messages.action"]')
  expect(action?.textContent).toBe(WORKTREE_COPY.refresh)
  action?.click()
  await flushPromises()
  expect(retry).toHaveBeenCalledOnce()
})

it('runs one shared recovery once and keeps same-label recoveries separate', async () => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  const refreshFirst = vi.fn(async () => {})
  const refreshSecond = vi.fn(async () => {})
  const reopen = vi.fn(async () => {})
  const sharedRefresh = { label: WORKTREE_COPY.refresh, run: refreshFirst }
  const common = { failure: { kind: 'worktree-inspection', repository: '/repo' },
    severity: 'error' as const, source: WORKTREE_COPY.heading, text: 'Inspection failed' }
  messages.add({ ...common, key: 'first', identity: { kind: 'worktree-inspection', subject: 'first' },
    action: sharedRefresh })
  messages.add({ ...common, key: 'second', identity: { kind: 'worktree-inspection', subject: 'second' },
    action: sharedRefresh })
  messages.add({ ...common, key: 'third', identity: { kind: 'worktree-inspection', subject: 'third' },
    action: { label: WORKTREE_COPY.refresh, run: refreshSecond } })
  messages.add({ ...common, key: 'fourth', identity: { kind: 'worktree-inspection', subject: 'fourth' },
    action: { label: 'Reopen', run: reopen } })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const rows = document.body.querySelectorAll<HTMLElement>('[data-ui="messages.item"]')
  expect(rows).toHaveLength(3)
  const sharedRow = [...rows].find(row => row.textContent?.includes('2×'))
  expect(sharedRow?.querySelector('[data-ui="messages.action"]')?.textContent).toBe(WORKTREE_COPY.refresh)
  sharedRow?.querySelector<HTMLButtonElement>('[data-ui="messages.action"]')?.click()
  await flushPromises()
  expect(refreshFirst).toHaveBeenCalledOnce()
  expect(refreshSecond).not.toHaveBeenCalled()
  expect(reopen).not.toHaveBeenCalled()
  const separateRow = [...rows].find(row => row !== sharedRow
    && row.querySelector('[data-ui="messages.action"]')?.textContent === WORKTREE_COPY.refresh)
  expect(separateRow).toBeDefined()
  separateRow?.querySelector<HTMLButtonElement>('[data-ui="messages.action"]')?.click()
  await flushPromises()
  expect(refreshSecond).toHaveBeenCalledOnce()
  sharedRow?.querySelector<HTMLButtonElement>('[data-ui="messages.dismiss"]')?.click()
  await nextTick()
  expect(messages.items.map(item => item.key)).toEqual(['third', 'fourth'])
})

it.each([true, false])('keeps different recovery availability separate when the older action is disabled: %s', async olderDisabled => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  const refresh = vi.fn(async () => {})
  const common = { failure: { kind: 'worktree-inspection', repository: '/repo' },
    severity: 'error' as const, source: WORKTREE_COPY.heading, text: 'Inspection failed' }
  messages.add({ ...common, key: 'older', identity: { kind: 'worktree-inspection', subject: 'older' },
    action: { label: WORKTREE_COPY.refresh, identity: 'refresh-repo', run: refresh, disabled: () => olderDisabled } })
  messages.add({ ...common, key: 'displayed', identity: { kind: 'worktree-inspection', subject: 'displayed' },
    action: { label: WORKTREE_COPY.refresh, identity: 'refresh-repo', run: refresh, disabled: () => !olderDisabled } })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  expect(document.body.querySelectorAll('[data-ui="messages.item"]')).toHaveLength(2)
  const actions = document.body.querySelectorAll<HTMLButtonElement>('[data-ui="messages.action"]')
  expect([...actions].filter(action => action.disabled)).toHaveLength(1)
  expect([...actions].filter(action => !action.disabled)).toHaveLength(1)
  const availableAction = [...actions].find(action => !action.disabled)
  availableAction?.click()
  await flushPromises()
  expect(refresh).toHaveBeenCalledOnce()
})

it('keeps different recoveries for one failure identity independently actionable', async () => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  const refreshFirst = vi.fn(async () => {})
  const refreshSecond = vi.fn(async () => {})
  const common = { key: 'inspection', identity: { kind: 'worktree-inspection' as const, subject: '/repo:/worktree' },
    failure: { kind: 'worktree-inspection', repository: '/repo' }, severity: 'error' as const,
    source: WORKTREE_COPY.heading, text: 'Inspection failed' }
  messages.add({ ...common, action: { label: WORKTREE_COPY.refresh, identity: 'refresh-first', run: refreshFirst } })
  messages.add({ ...common, action: { label: WORKTREE_COPY.refresh, identity: 'refresh-second', run: refreshSecond } })
  expect(messages.items).toHaveLength(2)
  expect(new Set(messages.items.map(item => item.key)).size).toBe(2)
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const rows = document.body.querySelectorAll<HTMLElement>('[data-ui="messages.item"]')
  expect(rows).toHaveLength(2)
  rows[0]?.querySelector<HTMLButtonElement>('[data-ui="messages.action"]')?.click()
  await flushPromises()
  expect(refreshFirst.mock.calls.length + refreshSecond.mock.calls.length).toBe(1)
  rows[1]?.querySelector<HTMLButtonElement>('[data-ui="messages.action"]')?.click()
  await flushPromises()
  expect(refreshFirst).toHaveBeenCalledOnce()
  expect(refreshSecond).toHaveBeenCalledOnce()
})

it('names the failed workspace session operation and exposes its cause', async () => {
  const pinia = createPinia()
  const settings = useSettingsStore(pinia)
  const detail = 'Storage is locked'
  settings.reportSessionError('restore', detail)
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const entry = document.body.querySelector<HTMLElement>('[data-ui="messages.item"]')
  expect(entry?.querySelector('.font-semibold')?.textContent).toBe(SETTINGS_COPY.sessionRestoreSource)
  expect(entry?.textContent).toContain(SETTINGS_COPY.sessionRestoreFailed)
  expect(entry?.textContent).toContain(detail)
  expect(useMessagesStore(pinia).items[0]?.key).toBe(SETTINGS_TOAST_KEYS.sessionRestore)
})

it('names a workspace session save failure separately from restore', async () => {
  const pinia = createPinia()
  const settings = useSettingsStore(pinia)
  const detail = 'Storage is full'
  settings.reportSessionError('save', detail)
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const entry = document.body.querySelector<HTMLElement>('[data-ui="messages.item"]')
  expect(entry?.querySelector('.font-semibold')?.textContent).toBe(SETTINGS_COPY.sessionSaveSource)
  expect(entry?.textContent).toContain(SETTINGS_COPY.sessionSaveFailed)
  expect(entry?.textContent).toContain(detail)
  expect(useMessagesStore(pinia).items[0]?.key).toBe(SETTINGS_TOAST_KEYS.sessionSave)
})

it('opens a keyboard accessible history and dismisses one message', async () => {
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  messages.add({ key: 'warning', severity: 'warning', source: 'Branches', text: 'Retry needed', detail: 'The branch moved' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const panel = document.body.querySelector<HTMLElement>('[data-ui="messages.panel"]')
  expect(panel?.getAttribute('role')).toBe('dialog')
  expect(panel?.textContent).toContain('The branch moved')
  panel?.querySelector<HTMLButtonElement>('[data-ui="messages.dismiss"]')?.click()
  await nextTick()
  expect(messages.items).toHaveLength(0)
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  expect(document.body.querySelector('[data-ui="messages.panel"]')).toBeNull()
})

it('renders identical summary and detail text once', async () => {
  const pinia = createPinia()
  useMessagesStore(pinia).add({ key: 'same-text', severity: 'error', source: 'History',
    text: 'Index read failed', detail: 'Index read failed' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const entry = document.body.querySelector<HTMLElement>('[data-ui="messages.item"]')
  expect(entry?.querySelectorAll('p')).toHaveLength(1)
  expect(entry?.textContent?.match(/Index read failed/g)).toHaveLength(1)
})

it('renders identical source and summary text once', async () => {
  const pinia = createPinia()
  useMessagesStore(pinia).add({ key: 'same-source', severity: 'error', source: 'Index read failed',
    text: 'Index read failed' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  const entry = document.body.querySelector<HTMLElement>('[data-ui="messages.item"]')
  expect(entry?.querySelectorAll('p')).toHaveLength(0)
  expect(entry?.textContent?.match(/Index read failed/g)).toHaveLength(1)
})

it('copies the detail and clears history', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined)
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  messages.add({ key: 'failure', severity: 'error', source: 'Repository', text: 'Could not refresh', detail: 'scheduler saturated' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  document.body.querySelector<HTMLButtonElement>('[data-ui="messages.copy"]')?.click()
  await flushPromises()
  expect(writeText).toHaveBeenCalledWith('scheduler saturated')
  document.body.querySelector<HTMLButtonElement>('[data-ui="messages.clear"]')?.click()
  await nextTick()
  expect(messages.items).toHaveLength(0)
})

it('publishes one clipboard failure through the messages store with the full consumer mounted', async () => {
  const writeText = vi.fn().mockRejectedValue(new Error('clipboard denied'))
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
  const pinia = createPinia()
  const messages = useMessagesStore(pinia)
  messages.add({ key: 'failure', severity: 'error', source: 'Repository', text: 'Could not refresh' })
  const copyDetail = vi.spyOn(messages, 'copyDetail')
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  document.body.querySelector<HTMLButtonElement>('[data-ui="messages.copy"]')?.click()
  await flushPromises()
  expect(copyDetail).toHaveBeenCalledOnce()
  expect(messages.items.filter(item => item.key === 'messages:clipboard')).toHaveLength(1)
  expect(messages.items.filter(item => item.key === 'messages:clipboard')[0]?.count).toBe(1)
})

it('focuses the panel after Clear all so Escape closes it', async () => {
  const pinia = createPinia()
  useMessagesStore(pinia).add({ key: 'failure', severity: 'error', source: 'Repository', text: 'Could not refresh' })
  const wrapper = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await wrapper.get('[data-ui="messages.trigger"]').trigger('click')
  await nextTick()
  document.body.querySelector<HTMLButtonElement>('[data-ui="messages.clear"]')?.click()
  await nextTick()
  const panel = document.body.querySelector<HTMLElement>('[data-ui="messages.panel"]')
  expect(document.activeElement).toBe(panel)
  panel?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  await nextTick()
  expect(document.body.querySelector('[data-ui="messages.panel"]')).toBeNull()
  expect(document.activeElement).toBe(wrapper.get('[data-ui="messages.trigger"]').element)
})
