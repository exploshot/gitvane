import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia } from 'pinia'

import GcRepositoryGrantsPanel from '@/components/organisms/GcRepositoryGrantsPanel.vue'
import { REPOSITORY_GRANTS_COPY } from '@/constants/repositoryGrants'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { IpcError, RepositoryGrantView } from '@/types/generated/bindings'

const { listRepositoryGrants, revokeRepositoryGrant, openRepository } = vi.hoisted(() => ({
  listRepositoryGrants: vi.fn(), revokeRepositoryGrant: vi.fn(), openRepository: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { listRepositoryGrants, revokeRepositoryGrant, openRepository } }))

enableAutoUnmount(afterEach)
beforeEach(() => { listRepositoryGrants.mockReset(); revokeRepositoryGrant.mockReset(); openRepository.mockReset() })
afterEach(() => { vi.useRealTimers(); document.body.innerHTML = '' })

const GRANT_A = { identity: 'a', canonicalPath: '/repos/a', grantedAtUnixSeconds: 1_700_000_000, active: true, identityChanged: false } as RepositoryGrantView
const GRANT_B = { identity: 'b', canonicalPath: '/repos/b', grantedAtUnixSeconds: 1_700_000_500, active: false, identityChanged: false } as RepositoryGrantView
const EXPECTED_GRANT_COUNT = 2
const EXPECTED_OVERLAP_REQUESTS = 2
const IPC_ERROR: IpcError = { code: 'ipc', message: 'refused' }

function mountPanel() {
  return mount(GcRepositoryGrantsPanel, { global: { plugins: [createPinia()], stubs: { teleport: true } } })
}

describe('GcRepositoryGrantsPanel', () => {
  it('tracks one grant listing without rendering an inline loading note', async () => {
    let finish!: (value: unknown) => void
    listRepositoryGrants.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const wrapper = mountPanel()
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks.filter(task => task.subject === REPOSITORY_GRANTS_COPY.loading)).toHaveLength(1)
    expect(wrapper.find('[data-ui="repo.grants.loading"]').exists()).toBe(false)
    finish({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
    await flushPromises()
    expect(tasks.tasks.filter(task => task.subject === REPOSITORY_GRANTS_COPY.loading)).toHaveLength(0)
  })

  it('shows unreadable-record recovery alongside usable grants without granting access', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_A, GRANT_B], unreadableCount: 2 } })
    const wrapper = mountPanel()
    await flushPromises()
    expect(wrapper.find('[data-ui="repo.grants.recovery"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_GRANTS_COPY.unreadable(2))).toHaveLength(1)
    const rows = wrapper.findAll('[data-ui="repo.grants.row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(EXPECTED_GRANT_COUNT)
    expect(rows[1]!.text()).toContain('Needs authorization')
    expect(openRepository).not.toHaveBeenCalled()
    expect(revokeRepositoryGrant).not.toHaveBeenCalled()
    openRepository.mockResolvedValue({ status: 'ok', data: null })
    await wrapper.get('[data-ui="repo.grants.authorize"]').trigger('click')
    await flushPromises()
    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(listRepositoryGrants).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-ui="repo.grants.recovery"]').exists()).toBe(false)
  })

  it('renders every row the backend returned, with a runtime population assertion', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_A, GRANT_B], unreadableCount: 0 } })
    const wrapper = mountPanel()
    await flushPromises()
    const rows = wrapper.findAll('[data-ui="repo.grants.row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(EXPECTED_GRANT_COUNT)
    expect(wrapper.text()).toContain('/repos/a')
    expect(wrapper.text()).toContain('/repos/b')
  })

  it('renders the empty state and no rows when the backend returns nothing', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
    const wrapper = mountPanel()
    await flushPromises()
    expect(wrapper.findAll('[data-ui="repo.grants.row"]')).toHaveLength(0)
    expect(wrapper.find('[data-ui="repo.grants.empty"]').exists()).toBe(true)
    expect(wrapper.text()).toContain(REPOSITORY_GRANTS_COPY.empty)
  })

  it('surfaces a listRepositoryGrants IpcError instead of swallowing it', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const wrapper = mountPanel()
    await flushPromises()
    const error = wrapper.find('[data-ui="repo.grants.error"]')
    expect(error.exists()).toBe(false)
    expect(wrapper.text()).not.toContain(IPC_ERROR.message)
    expect(useMessagesStore().items.at(-1)?.text).toBe(IPC_ERROR.message)
    const failures = useMessagesStore().items.filter(item => item.key === 'repository-grants:read')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })

  it.each(['result', 'rejection'] as const)('publishes one retryable %s scheduler refusal after bounded retries', async kind => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const failure: IpcError = { code: 'scheduler_saturated', message: 'Grant scheduler saturated' }
    if (kind === 'result') listRepositoryGrants.mockResolvedValue({ status: 'error', error: failure })
    else listRepositoryGrants.mockRejectedValue(failure)
    const wrapper = mountPanel()
    await flushPromises()
    expect(listRepositoryGrants).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items.filter(item => item.text === failure.message)).toHaveLength(0)
    for (let attempt = 2; attempt <= TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * TRANSIENT_READ_RETRY.multiplier ** (attempt - 2))
      await flushPromises()
      expect(listRepositoryGrants).toHaveBeenCalledTimes(attempt)
      if (attempt < TRANSIENT_READ_RETRY.attempts) {
        expect(useMessagesStore().items.filter(item => item.text === failure.message)).toHaveLength(0)
      }
    }
    expect(wrapper.find('[data-ui="repo.grants.retry"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.grants.empty"]').exists()).toBe(false)
    const messages = useMessagesStore().items.filter(item => item.text === failure.message)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.failure?.code).toBe('scheduler_saturated')
    expect(messages[0]?.action?.run).toBeTypeOf('function')
    expect(useBackgroundTasksStore().failures.filter(item => item.message === failure.message)).toHaveLength(0)
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
    await useMessagesStore().act(messages[0]!.id)
    await flushPromises()
    expect(listRepositoryGrants).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(useMessagesStore().items.filter(item => item.text === failure.message)).toHaveLength(0)
    expect(wrapper.find('[data-ui="repo.grants.empty"]').exists()).toBe(true)
  })

  it('keeps a recovered scheduler refusal in the grant loading task', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    listRepositoryGrants.mockResolvedValueOnce({ status: 'error', error: {
      code: 'scheduler_saturated', message: 'Grant scheduler saturated',
    } }).mockResolvedValueOnce({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
    const wrapper = mountPanel()
    await flushPromises()
    expect(listRepositoryGrants).toHaveBeenCalledTimes(1)
    expect(useBackgroundTasksStore().tasks.filter(task => task.subject === REPOSITORY_GRANTS_COPY.loading)).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
    await flushPromises()
    expect(listRepositoryGrants).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-ui="repo.grants.empty"]').exists()).toBe(true)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('does not publish an older list failure after authorization loads newer grants', async () => {
    let finishOld: (value: unknown) => void = () => undefined
    listRepositoryGrants.mockImplementationOnce(() => new Promise(resolve => { finishOld = resolve }))
    listRepositoryGrants.mockResolvedValueOnce({ status: 'ok', data: { grants: [GRANT_A], unreadableCount: 0 } })
    openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: GRANT_A.canonicalPath } })
    const wrapper = mountPanel()
    await wrapper.get('[data-ui="repo.grants.authorize"]').trigger('click')
    await flushPromises()
    const rows = wrapper.findAll('[data-ui="repo.grants.row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(listRepositoryGrants.mock.calls.length).toBeGreaterThan(0)
    expect(listRepositoryGrants).toHaveBeenCalledTimes(EXPECTED_OVERLAP_REQUESTS)
    finishOld({ status: 'error', error: IPC_ERROR })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === IPC_ERROR.message)).toHaveLength(0)
  })

  it('does not publish a list failure after the full grants panel unmounts', async () => {
    let finishRead: ((value: unknown) => void) | undefined
    listRepositoryGrants.mockImplementationOnce(() => new Promise(resolve => { finishRead = resolve }))
    const wrapper = mountPanel()
    wrapper.unmount()
    finishRead?.({ status: 'error', error: IPC_ERROR })
    await flushPromises()
    expect(listRepositoryGrants).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('does not revoke until the confirmation dialog is confirmed', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_A], unreadableCount: 0 } })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    await flushPromises()
    expect(revokeRepositoryGrant).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="repo.grants.confirm.confirm"]').exists()).toBe(true)

    revokeRepositoryGrant.mockResolvedValue({ status: 'ok', data: true })
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
    await wrapper.find('[data-ui="repo.grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    expect(revokeRepositoryGrant).toHaveBeenCalledTimes(1)
    expect(revokeRepositoryGrant).toHaveBeenCalledWith('a')
  })

  it('cancelling the confirmation never calls revoke', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_A], unreadableCount: 0 } })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.confirm.cancel"]').trigger('click')
    await flushPromises()
    expect(revokeRepositoryGrant).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="repo.grants.confirm.confirm"]').exists()).toBe(false)
  })

  it('surfaces a false revoke result as staleness rather than reporting success', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_A], unreadableCount: 0 } })
    revokeRepositoryGrant.mockResolvedValue({ status: 'ok', data: false })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="repo.grants.stale-notice"]').exists()).toBe(false)
    const notices = useMessagesStore().items.filter(item => item.text === REPOSITORY_GRANTS_COPY.staleNotice)
    expect(notices).toHaveLength(1)
    expect(notices[0]?.key).toBe('repository-grants:stale:a')
    expect(wrapper.find('[data-ui="repo.grants.confirm.confirm"]').exists()).toBe(true)
  })

  it('blocks selecting another grant while a revocation is pending', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_A, GRANT_B], unreadableCount: 0 } })
    let resolveRevoke!: (value: { status: 'ok', data: boolean }) => void
    revokeRepositoryGrant.mockImplementation(() => new Promise(resolve => { resolveRevoke = resolve }))
    const wrapper = mountPanel()
    await flushPromises()
    const rows = wrapper.findAll('[data-ui="repo.grants.row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(EXPECTED_GRANT_COUNT)
    await rows[0]!.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    await wrapper.find('[data-ui="repo.grants.confirm.confirm"]').trigger('click')
    await wrapper.vm.$nextTick()
    expect(revokeRepositoryGrant).toHaveBeenCalledTimes(1)
    expect(revokeRepositoryGrant).toHaveBeenCalledWith(GRANT_A.identity)
    expect(wrapper.find('[data-ui="repo.grants.confirm.confirm"]').attributes('disabled')).toBeDefined()
    await rows[1]!.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    expect(wrapper.find('[role="alertdialog"]').text()).toContain(GRANT_A.canonicalPath)
    resolveRevoke({ status: 'ok', data: true })
    await flushPromises()
    expect(revokeRepositoryGrant).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
  })

  it('surfaces a revokeRepositoryGrant IpcError instead of swallowing it', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_A], unreadableCount: 0 } })
    revokeRepositoryGrant.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    const error = wrapper.find('[data-ui="repo.grants.error"]')
    expect(error.exists()).toBe(false)
    expect(wrapper.text()).not.toContain(IPC_ERROR.message)
    expect(useMessagesStore().items.at(-1)?.text).toBe(IPC_ERROR.message)
    expect(useMessagesStore().items.at(-1)?.source).toBe(REPOSITORY_GRANTS_COPY.revoke)
    expect(useMessagesStore().items.filter(item => item.text === IPC_ERROR.message)).toHaveLength(1)
  })
})
