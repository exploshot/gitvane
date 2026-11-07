import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcCloneModal from '@/components/organisms/GcCloneModal.vue'
import GcBackgroundTasks from '@/components/organisms/GcBackgroundTasks.vue'
import { CLONE_MODAL_COPY } from '@/constants/clone'
import { REPOSITORY_COPY } from '@/constants/copy'
import { LOCAL_CLONE_COPY, LOCAL_CLONE_FAILURE_COPY, LOCAL_CLONE_TASK_SCOPE } from '@/constants/localClone'
import { REMOTE_CLONE_COPY, REMOTE_CLONE_FAILURE_COPY, REMOTE_CLONE_LISTENER_TASK_KEY, REMOTE_CLONE_REFUSAL_COPY } from '@/constants/remoteClone'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useRepositoryStore } from '@/stores/repository'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { OpenRepositoryPathResult } from '@/composables/useRepositoryNavigation'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const commands = vi.hoisted(() => ({
  startRemoteClone: vi.fn(), cancelRemoteClone: vi.fn(), startLocalClone: vi.fn(), cancelLocalClone: vi.fn(),
  pickCloneDestination: vi.fn(),
}))
const openPath = vi.hoisted(() => vi.fn())
const navigationMode = vi.hoisted(() => ({ actual: false }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/composables/useRepositoryNavigation', async importOriginal => {
  const actual = await importOriginal<typeof import('@/composables/useRepositoryNavigation')>()
  return { ...actual, useRepositoryNavigation: () => navigationMode.actual
    ? actual.useRepositoryNavigation() : { openPath } }
})

const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const JOB = 'clone-job-fixture-one'
const NEXT_JOB = 'clone-job-fixture-two'
const URL = 'https://example.com/org/repo.git'
const DESTINATION = '/srv/repo'
const COMPLETED_DESTINATION = '/srv/completed-repo'
const ENDPOINT = 'ssh://user@host:22/srv/repo'

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })
beforeEach(() => { vi.resetAllMocks(); navigationMode.actual = false })

function mountModal() {
  const pinia = createPinia()
  const connections = useRemoteConnectionsStore(pinia)
  const wrapper = mount(GcCloneModal, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
  return { wrapper, connections, pinia }
}

function connectSession(connections: ReturnType<typeof useRemoteConnectionsStore>) {
  connections.connections[ENDPOINT] = {
    endpoint: ENDPOINT, host: 'host', user: 'user', port: 22, path: '/srv/repo', label: 'repo',
    sessionId: SESSION, incarnation: INCARNATION, daemonVersion: '1.0.0', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
  }
}

async function cancelBackgroundClone(pinia: ReturnType<typeof createPinia>) {
  const tasks = useBackgroundTasksStore(pinia)
  const task = tasks.tasks.find(candidate => candidate.kind === 'clone')
  expect(task).toBeDefined()
  if (task !== undefined) tasks.cancel(task.id)
  await flushPromises()
}

async function clickBackgroundCloneOpen(): Promise<void> {
  await flushPromises()
  const button = document.body.querySelector<HTMLButtonElement>('[data-ui="background-tasks.open-clone"]')
  expect(button).not.toBeNull()
  button?.click()
}

async function openAndFillRemote(wrapper: ReturnType<typeof mountModal>['wrapper']) {
  const instance = wrapper.vm as unknown as { show: () => void }
  instance.show()
  await wrapper.vm.$nextTick()
  await wrapper.get('[data-ui="clone-modal.tab-remote"]').trigger('click')
  await wrapper.get('[data-ui="clone-modal.remote-url"]').setValue(URL)
  await wrapper.get('[data-ui="clone-modal.remote-destination"]').setValue(DESTINATION)
}

describe('GcCloneModal', () => {
  it('switches between the Local and Remote tabs', async () => {
    const { wrapper } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-ui="clone-modal.tab-local"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.find('[data-ui="clone-modal.panel-local"]').exists()).toBe(true)
    await wrapper.get('[data-ui="clone-modal.tab-remote"]').trigger('click')
    expect(wrapper.get('[data-ui="clone-modal.tab-remote"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.find('[data-ui="clone-modal.panel-remote"]').exists()).toBe(true)
  })

  it('selects and focuses both clone tabs with arrow keys', async () => {
    const pinia = createPinia()
    const wrapper = mount(GcCloneModal, { attachTo: document.body, global: { plugins: [pinia] } })
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await flushPromises()
    const liveTabs = () => [...document.body.querySelectorAll<HTMLButtonElement>('[role="tablist"] [role="tab"]')]
    const tabs = liveTabs()
    expect(tabs).toHaveLength(2)
    const [local, remote] = tabs as [HTMLButtonElement, HTMLButtonElement]
    expect(tabs.map((tab) => tab.getAttribute('tabindex'))).toEqual(['0', '-1'])
    local.focus()

    local.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true, cancelable: true }))
    await flushPromises()
    expect(liveTabs()).toEqual([local, remote])
    expect(document.activeElement).toBe(remote)
    expect(remote.getAttribute('aria-selected')).toBe('true')
    expect(tabs.map((tab) => tab.getAttribute('tabindex'))).toEqual(['-1', '0'])
    expect(document.body.querySelector('[data-ui="clone-modal.panel-remote"]')).not.toBeNull()

    remote.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true, cancelable: true }))
    await flushPromises()
    expect(liveTabs()).toEqual([local, remote])
    expect(document.activeElement).toBe(local)
    expect(local.getAttribute('aria-selected')).toBe('true')
    expect(document.body.querySelector('[data-ui="clone-modal.panel-local"]')).not.toBeNull()
  })

  it('disables the local start action until both fields are valid', async () => {
    const { wrapper } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    expect(wrapper.get('.gc-modal-actions').findAll('button').map(button => button.attributes('data-ui'))).toEqual([
      'clone-modal.close', 'clone-modal.local-start',
    ])
    expect(wrapper.get('[data-ui="clone-modal.local-start"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue('relative/not/absolute')
    expect(wrapper.get('[data-ui="clone-modal.local-start"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    expect(wrapper.get('[data-ui="clone-modal.local-start"]').attributes('disabled')).toBeUndefined()
  })

  it('browses for a clone parent and fills a new repository destination without opening it', async () => {
    commands.pickCloneDestination.mockResolvedValue({ status: 'ok', data: '/srv/projects' })
    const { wrapper } = mountModal()
    ;(wrapper.vm as unknown as { show: () => void }).show()
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-ui="clone-modal.local-browse"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-browse"]').trigger('click')
    await flushPromises()
    expect(commands.pickCloneDestination).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="clone-modal.local-destination"]').element).toHaveProperty('value', '/srv/projects/repo')
    expect(openPath).not.toHaveBeenCalled()
    expect(commands.startLocalClone).not.toHaveBeenCalled()
  })

  it('names a browsed destination from an SSH clone URL at the filesystem root', async () => {
    commands.pickCloneDestination.mockResolvedValue({ status: 'ok', data: '/' })
    const { wrapper } = mountModal()
    ;(wrapper.vm as unknown as { show: () => void }).show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue('git@example.com:org/repo.git')
    await wrapper.get('[data-ui="clone-modal.local-browse"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="clone-modal.local-destination"]').element).toHaveProperty('value', '/repo')
  })

  it('keeps the destination and error clear when the clone folder dialog is cancelled', async () => {
    commands.pickCloneDestination.mockResolvedValue({ status: 'ok', data: null })
    const { wrapper, pinia } = mountModal()
    ;(wrapper.vm as unknown as { show: () => void }).show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-browse"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="clone-modal.local-destination"]').element).toHaveProperty('value', DESTINATION)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it('records a typed clone folder picker failure', async () => {
    commands.pickCloneDestination.mockResolvedValue({ status: 'error', error: { code: 'repo', message: 'Folder unavailable' } })
    const { wrapper, pinia } = mountModal()
    ;(wrapper.vm as unknown as { show: () => void }).show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-browse"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore(pinia).items).toHaveLength(1)
    expect(useMessagesStore(pinia).items[0]).toMatchObject({ text: 'Folder unavailable', count: 1 })
  })

  it('starts a local clone from valid form input and tracks its running stage in Background jobs', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, pinia } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    expect(commands.startLocalClone).toHaveBeenCalledWith(expect.objectContaining({ url: URL, destination: DESTINATION }))
    const { useLocalCloneStore } = await import('@/stores/localClone')
    const localClones = useLocalCloneStore(pinia)
    localClones.applyProgressEvent({
      jobId: JOB, update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 3, totalUnits: 9 } },
    })
    await flushPromises()
    expect(useBackgroundTasksStore(pinia).tasks[0]?.progress).toEqual({ completed: 3, total: 9 })
    expect(wrapper.find('[data-ui="clone-progress"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="clone-modal.local-open"]').exists()).toBe(false)
  })

  it('opens the successful completion destination from its Background jobs row', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, pinia } = mountModal()
    openPath.mockResolvedValueOnce({ status: 'opened' })
    const background = mount(GcBackgroundTasks, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    const { useLocalCloneStore } = await import('@/stores/localClone')
    const localClones = useLocalCloneStore(pinia)
    localClones.applyProgressEvent({
      jobId: JOB, update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: COMPLETED_DESTINATION } },
    })
    await flushPromises()
    expect(wrapper.find('[data-ui="clone-progress"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="clone-modal.local-open"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    const completedTask = useBackgroundTasksStore(pinia).tasks[0]
    expect(completedTask?.identityKey).toBe(`${LOCAL_CLONE_TASK_SCOPE}:${JOB}`)
    expect(completedTask?.outcome).toBe('finished')
    expect(completedTask?.completedDestination).toBe(COMPLETED_DESTINATION)
    await background.get('[data-ui="background-tasks.trigger"]').trigger('click')
    await clickBackgroundCloneOpen()
    await flushPromises()
    expect(openPath).toHaveBeenCalledTimes(1)
    expect(openPath).toHaveBeenCalledWith(COMPLETED_DESTINATION)
    background.unmount()
  })

  async function finishLocalClone(open: ReturnType<typeof mountModal>) {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const instance = open.wrapper.vm as unknown as { show: () => void }
    instance.show()
    await open.wrapper.vm.$nextTick()
    await open.wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await open.wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await open.wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    const { useLocalCloneStore } = await import('@/stores/localClone')
    useLocalCloneStore(open.pinia).applyProgressEvent({
      jobId: JOB, update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DESTINATION } },
    })
    await flushPromises()
    return mount(GcBackgroundTasks, { attachTo: document.body, global: { plugins: [open.pinia], stubs: { teleport: true } } })
  }

  it('opens a cloned repository from Background jobs while the modal returns to its form', async () => {
    const open = mountModal()
    openPath.mockResolvedValueOnce({ status: 'pending' })
    const background = await finishLocalClone(open)
    await background.get('[data-ui="background-tasks.trigger"]').trigger('click')
    await clickBackgroundCloneOpen()
    await flushPromises()
    expect(openPath).toHaveBeenCalledTimes(1)
    expect(open.wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    background.unmount()
  })

  it('keeps a missing cloned repository unavailable without a failure message', async () => {
    navigationMode.actual = true
    const open = mountModal()
    const background = await finishLocalClone(open)
    useRecentRepositories(open.pinia).repositories = [{ path: DESTINATION, openedAt: 1, availability: 'missing' }]
    await background.get('[data-ui="background-tasks.trigger"]').trigger('click')
    await clickBackgroundCloneOpen()
    await flushPromises()
    expect(openPath).not.toHaveBeenCalled()
    expect(open.wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    const repository = useRepositoryStore(open.pinia)
    expect(repository.repoPath).toBe(DESTINATION)
    expect(repository.loadState).toBe('error')
    expect(repository.error?.message).toBe(REPOSITORY_COPY.unavailableDetail)
    expect(useMessagesStore(open.pinia).items.filter(item => item.text === REPOSITORY_COPY.unavailableDetail)).toHaveLength(0)
    background.unmount()
  })

  it('records one Background jobs failure when opening a completed clone throws', async () => {
    const open = mountModal()
    openPath.mockRejectedValueOnce(new Error('Open failed'))
    const background = await finishLocalClone(open)
    await background.get('[data-ui="background-tasks.trigger"]').trigger('click')
    await clickBackgroundCloneOpen()
    await flushPromises()
    expect(useBackgroundTasksStore(open.pinia).failures.filter(failure => failure.message === 'Open failed')).toHaveLength(1)
    const published = useMessagesStore(open.pinia).items.filter(item => item.text === 'Open failed')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    background.unmount()
  })

  it('uses a platform-neutral destination placeholder on the Local tab', async () => {
    const { wrapper } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    const placeholder = wrapper.get('[data-ui="clone-modal.local-destination"]').attributes('placeholder')
    expect(placeholder).toBe(LOCAL_CLONE_COPY.destinationPlaceholder)
    expect(placeholder).not.toContain('/home/')
  })

  it('keeps a reopened modal open when an earlier clone open completes', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, pinia } = mountModal()
    const background = mount(GcBackgroundTasks, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
    let completeOpen: (() => void) | undefined
    openPath.mockImplementationOnce(() => new Promise<OpenRepositoryPathResult>((resolve) => { completeOpen = () => resolve({ status: 'opened' }) }))
    const instance = wrapper.vm as unknown as { show: () => void, close: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    const { useLocalCloneStore } = await import('@/stores/localClone')
    useLocalCloneStore(pinia).applyProgressEvent({
      jobId: JOB, update: { kind: 'finished', value: { type: 'succeeded', headOid: null, destination: DESTINATION } },
    })
    await flushPromises()
    const completedTask = useBackgroundTasksStore(pinia).tasks[0]
    expect(completedTask?.identityKey).toBe(`${LOCAL_CLONE_TASK_SCOPE}:${JOB}`)
    expect(completedTask?.outcome).toBe('finished')
    expect(completedTask?.completedDestination).toBe(DESTINATION)
    await background.get('[data-ui="background-tasks.trigger"]').trigger('click')
    await clickBackgroundCloneOpen()
    instance.close()
    instance.show()
    await wrapper.vm.$nextTick()
    expect(completeOpen).toBeTypeOf('function')
    completeOpen?.()
    await flushPromises()
    expect(wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(true)
    background.unmount()
  })

  it('keeps a local listener failure visible across form resets and clone attempts', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, pinia } = mountModal()
    const { useLocalCloneStore } = await import('@/stores/localClone')
    const localClones = useLocalCloneStore(pinia)
    localClones.reportListenerFailure()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    const published = useMessagesStore(pinia).items.filter(item => item.text === LOCAL_CLONE_COPY.notificationsUnavailable)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore(pinia).items.filter(item => item.text === LOCAL_CLONE_COPY.notificationsUnavailable)).toHaveLength(1)
  })

  it('keeps a remote listener failure in messages and Background jobs across form resets', async () => {
    const { wrapper, pinia } = mountModal()
    const { useRemoteCloneStore } = await import('@/stores/remoteClone')
    useRemoteCloneStore(pinia).reportListenerFailure()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    const entries = useMessagesStore(pinia).items.filter(item => item.text === REMOTE_CLONE_COPY.notificationsUnavailable)
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
    expect(useBackgroundTasksStore(pinia).completed.filter(task =>
      task.identityKey === REMOTE_CLONE_LISTENER_TASK_KEY && task.outcome === 'failed')).toHaveLength(1)
    const background = mount(GcBackgroundTasks, { attachTo: document.body, global: { plugins: [pinia] } })
    await background.get('[data-ui="background-tasks.trigger"]').trigger('click')
    await flushPromises()
    expect(document.querySelectorAll('[data-ui="background-tasks.completed-task"]')).toHaveLength(1)
    background.unmount()
  })

  it('shows the consent-declined failure reason for a refused local clone start', async () => {
    commands.startLocalClone.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_clone', message: 'local clone consent was declined', remoteClone: { schemaVersion: 1, code: 'consentDeclined' } },
    })
    const { wrapper, pinia } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    const published = useMessagesStore(pinia).items.filter(item => item.text === REMOTE_CLONE_REFUSAL_COPY.consentDeclined)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('reaches a terminal failed state with mapped failure copy from a local clone progress event', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, pinia } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    const { useLocalCloneStore } = await import('@/stores/localClone')
    const localClones = useLocalCloneStore(pinia)
    localClones.applyProgressEvent({
      jobId: JOB, update: { kind: 'finished', value: { type: 'failed', failure: 'destinationConflict', detail: 'already exists' } },
    })
    await flushPromises()
    expect(wrapper.find('[data-ui="clone-progress.terminal"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="clone-progress.terminal-detail"]').exists()).toBe(false)
    expect(useMessagesStore(pinia).items).toMatchObject([{ text: LOCAL_CLONE_FAILURE_COPY.destinationConflict, detail: 'already exists' }])
    await wrapper.vm.$nextTick()
    expect(useMessagesStore(pinia).items).toHaveLength(1)
    expect(useMessagesStore(pinia).items[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="clone-modal.local-open"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    expect(useBackgroundTasksStore(pinia).failures).toMatchObject([{ message: LOCAL_CLONE_FAILURE_COPY.destinationConflict }])
  })

  it('closes itself, records a return intent, and asks the topbar to open the connect dialog', async () => {
    const { wrapper, pinia } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.tab-remote"]').trigger('click')
    expect(wrapper.get('[data-ui="clone-modal.remote-no-session"]').text()).toBe(CLONE_MODAL_COPY.remoteNoSession)
    await wrapper.get('[data-ui="clone-modal.remote-connect"]').trigger('click')
    expect(wrapper.emitted('connect-remote')).toHaveLength(1)
    expect(wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    const { useRemoteCloneStore } = await import('@/stores/remoteClone')
    const clones = useRemoteCloneStore(pinia)
    expect(clones.remoteConnectReturnIntent).not.toBeNull()
  })

  it('reopens on the Remote tab without resetting the form when the connect dialog hands control back', async () => {
    const { wrapper } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void, reopenOnRemoteTab: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.tab-remote"]').trigger('click')
    await wrapper.get('[data-ui="clone-modal.remote-connect"]').trigger('click')
    await wrapper.vm.$nextTick()
    expect(wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    instance.reopenOnRemoteTab()
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-ui="clone-modal.tab-remote"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.find('[data-ui="clone-modal.panel-remote"]').exists()).toBe(true)
  })

  it('starts a clone from valid form input and shows the running stage', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, connections, pinia } = mountModal()
    connectSession(connections)
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    expect(commands.startRemoteClone).toHaveBeenCalledWith(SESSION, INCARNATION, expect.objectContaining({ url: URL, destination: DESTINATION }))
    const { useRemoteCloneStore } = await import('@/stores/remoteClone')
    const clones = useRemoteCloneStore(pinia)
    clones.applyProgressFrame({
      jsonrpc: '2.0', protocolVersion: REMOTE_PROTOCOL_VERSION, method: 'clone.progress',
      sessionId: SESSION, incarnation: INCARNATION, jobId: JOB, sequence: '1',
      update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 3, totalUnits: 9 } },
    })
    await flushPromises()
    expect(useBackgroundTasksStore(pinia).tasks[0]?.progress).toEqual({ completed: 3, total: 9 })
    expect(wrapper.find('[data-ui="clone-progress"]').exists()).toBe(false)
  })

  it('disables the remote start action until both fields are valid', async () => {
    const { wrapper, connections } = mountModal()
    connectSession(connections)
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.tab-remote"]').trigger('click')
    expect(wrapper.get('[data-ui="clone-modal.remote-start"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="clone-modal.remote-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.remote-destination"]').setValue('relative/not/absolute')
    expect(wrapper.get('[data-ui="clone-modal.remote-start"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="clone-modal.remote-destination"]').setValue(DESTINATION)
    expect(wrapper.get('[data-ui="clone-modal.remote-start"]').attributes('disabled')).toBeUndefined()
  })

  it('shows the refusal message mapped from a typed start error code', async () => {
    commands.startRemoteClone.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_clone', message: 'clone url must not contain embedded credentials', remoteClone: { schemaVersion: 1, code: 'embeddedCredentials' } },
    })
    const { wrapper, connections, pinia } = mountModal()
    connectSession(connections)
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore(pinia).items.at(-1)?.text).toBe(REMOTE_CLONE_REFUSAL_COPY.embeddedCredentials)
  })

  it('falls back to the raw backend message for an unmapped start error', async () => {
    commands.startRemoteClone.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_clone', message: 'clone refusal variant added after this frontend shipped' },
    })
    const { wrapper, connections, pinia } = mountModal()
    connectSession(connections)
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore(pinia).items.at(-1)?.text).toBe('clone refusal variant added after this frontend shipped')
  })

  it('reaches a terminal failed state with mapped failure copy from a progress frame', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, connections, pinia } = mountModal()
    connectSession(connections)
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    await flushPromises()
    const { useRemoteCloneStore } = await import('@/stores/remoteClone')
    const clones = useRemoteCloneStore(pinia)
    clones.applyProgressFrame({
      jsonrpc: '2.0', protocolVersion: REMOTE_PROTOCOL_VERSION, method: 'clone.progress',
      sessionId: SESSION, incarnation: INCARNATION, jobId: JOB, sequence: '1',
      update: { kind: 'finished', value: { type: 'failed', failure: 'authenticationRejected', detail: 'bad key' } },
    })
    await flushPromises()
    expect(wrapper.find('[data-ui="clone-progress.terminal"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="clone-progress.cancel"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="clone-progress.terminal-detail"]').exists()).toBe(false)
    expect(useMessagesStore(pinia).items).toMatchObject([{ text: REMOTE_CLONE_FAILURE_COPY.authenticationRejected, detail: 'bad key' }])
    await wrapper.vm.$nextTick()
    expect(useMessagesStore(pinia).items).toHaveLength(1)
    expect(useMessagesStore(pinia).items[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="clone-modal.body"]').exists()).toBe(false)
    expect(useBackgroundTasksStore(pinia).failures).toMatchObject([{ message: REMOTE_CLONE_FAILURE_COPY.authenticationRejected }])
  })

  it('cancels a running clone through the store action', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    commands.cancelRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: true } })
    const { wrapper, connections, pinia } = mountModal()
    connectSession(connections)
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    await flushPromises()
    await cancelBackgroundClone(pinia)
    expect(commands.cancelRemoteClone).toHaveBeenCalledWith(SESSION, INCARNATION, JOB)
    expect(useBackgroundTasksStore(pinia).tasks[0]?.cancelling).toBe(true)
  })

  it('shows a typed local cancellation error while the clone remains active', async () => {
    commands.startLocalClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    commands.cancelLocalClone.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Cancellation was refused' } })
    const { wrapper, pinia } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    await cancelBackgroundClone(pinia)
    const published = useMessagesStore(pinia).items.filter(item => item.text === 'Cancellation was refused')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(useBackgroundTasksStore(pinia).tasks[0]?.cancelling).toBe(false)
  })

  it('shows a typed remote cancellation error while the clone remains active', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    commands.cancelRemoteClone.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Remote cancellation was refused' } })
    const { wrapper, connections, pinia } = mountModal()
    connectSession(connections)
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    await flushPromises()
    await cancelBackgroundClone(pinia)
    const published = useMessagesStore(pinia).items.filter(item => item.text === 'Remote cancellation was refused')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(useBackgroundTasksStore(pinia).tasks[0]?.cancelling).toBe(false)
  })

  it('publishes a late local cancellation error after the modal reopens', async () => {
    commands.startLocalClone
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: NEXT_JOB, destination: DESTINATION } })
    let resolveCancel!: (value: { status: 'error', error: { code: string, message: string } }) => void
    commands.cancelLocalClone.mockImplementation(() => new Promise(resolve => { resolveCancel = resolve }))
    const { wrapper, pinia } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void, close: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    await cancelBackgroundClone(pinia)
    instance.close()
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    await flushPromises()
    resolveCancel({ status: 'error', error: { code: 'git', message: 'Old local cancellation failed' } })
    await flushPromises()
    const { useLocalCloneStore } = await import('@/stores/localClone')
    const localClones = useLocalCloneStore(pinia)
    expect(localClones.jobFor(NEXT_JOB)).not.toBeNull()
    expect(useMessagesStore(pinia).items.some(item => item.text === 'Old local cancellation failed')).toBe(true)
  })

  it('publishes a late remote cancellation error after the modal reopens', async () => {
    commands.startRemoteClone
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
      .mockResolvedValueOnce({ status: 'ok', data: { jobId: NEXT_JOB, destination: DESTINATION } })
    let resolveCancel!: (value: { status: 'error', error: { code: string, message: string } }) => void
    commands.cancelRemoteClone.mockImplementation(() => new Promise(resolve => { resolveCancel = resolve }))
    const { wrapper, connections, pinia } = mountModal()
    connectSession(connections)
    const instance = wrapper.vm as unknown as { show: () => void, close: () => void }
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    await flushPromises()
    await cancelBackgroundClone(pinia)
    instance.close()
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    await flushPromises()
    resolveCancel({ status: 'error', error: { code: 'git', message: 'Old remote cancellation failed' } })
    await flushPromises()
    const { useRemoteCloneStore } = await import('@/stores/remoteClone')
    const clones = useRemoteCloneStore(pinia)
    expect(clones.jobFor(NEXT_JOB)).not.toBeNull()
    expect(useMessagesStore(pinia).items.some(item => item.text === 'Old remote cancellation failed')).toBe(true)
  })

  it('does not attach a late local clone result to a reopened dialog session', async () => {
    let resolveStart!: (value: { status: 'ok', data: { jobId: string, destination: string } }) => void
    commands.startLocalClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const { wrapper } = mountModal()
    const instance = wrapper.vm as unknown as { show: () => void, close: () => void }
    instance.show()
    await wrapper.vm.$nextTick()
    await wrapper.get('[data-ui="clone-modal.local-url"]').setValue(URL)
    await wrapper.get('[data-ui="clone-modal.local-destination"]').setValue(DESTINATION)
    await wrapper.get('[data-ui="clone-modal.local-start"]').trigger('click')
    instance.close()
    instance.show()
    await wrapper.vm.$nextTick()
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    await flushPromises()
    expect(wrapper.find('[data-ui="clone-modal.local-url"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="clone-progress"]').exists()).toBe(false)
  })

  it('does not attach a late remote clone result to a reopened dialog session', async () => {
    let resolveStart!: (value: { status: 'ok', data: { jobId: string, destination: string } }) => void
    commands.startRemoteClone.mockImplementation(() => new Promise(resolve => { resolveStart = resolve }))
    const { wrapper, connections } = mountModal()
    connectSession(connections)
    const instance = wrapper.vm as unknown as { close: () => void }
    await openAndFillRemote(wrapper)
    await wrapper.get('[data-ui="clone-modal.remote-start"]').trigger('click')
    instance.close()
    await openAndFillRemote(wrapper)
    resolveStart({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    await flushPromises()
    expect(wrapper.find('[data-ui="clone-modal.remote-url"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="clone-progress"]').exists()).toBe(false)
  })
})
