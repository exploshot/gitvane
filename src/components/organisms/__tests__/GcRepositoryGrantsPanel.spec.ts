import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepositoryGrantsPanel from '@/components/organisms/GcRepositoryGrantsPanel.vue'
import { REPOSITORY_GRANTS_COPY } from '@/constants/repositoryGrants'
import type { IpcError, RepositoryGrantView } from '@/types/generated/bindings'

const { listRepositoryGrants, revokeRepositoryGrant } = vi.hoisted(() => ({
  listRepositoryGrants: vi.fn(), revokeRepositoryGrant: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { listRepositoryGrants, revokeRepositoryGrant } }))

enableAutoUnmount(afterEach)
beforeEach(() => { listRepositoryGrants.mockReset(); revokeRepositoryGrant.mockReset() })
afterEach(() => { document.body.innerHTML = '' })

const GRANT_A: RepositoryGrantView = { identity: 'a', canonicalPath: '/repos/a', grantedAtUnixSeconds: 1_700_000_000, active: true }
const GRANT_B: RepositoryGrantView = { identity: 'b', canonicalPath: '/repos/b', grantedAtUnixSeconds: 1_700_000_500, active: false }
const EXPECTED_GRANT_COUNT = 2
const IPC_ERROR: IpcError = { code: 'ipc', message: 'refused' }

function mountPanel() {
  return mount(GcRepositoryGrantsPanel, { global: { stubs: { teleport: true } } })
}

describe('GcRepositoryGrantsPanel', () => {
  it('renders every row the backend returned, with a runtime population assertion', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: [GRANT_A, GRANT_B] })
    const wrapper = mountPanel()
    await flushPromises()
    const rows = wrapper.findAll('[data-ui="repo.grants.row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(EXPECTED_GRANT_COUNT)
    expect(wrapper.text()).toContain('/repos/a')
    expect(wrapper.text()).toContain('/repos/b')
  })

  it('renders the empty state and no rows when the backend returns nothing', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: [] })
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
    expect(error.exists()).toBe(true)
    expect(error.text()).toContain(IPC_ERROR.message)
  })

  it('does not revoke until the confirmation dialog is confirmed', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: [GRANT_A] })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    await flushPromises()
    expect(revokeRepositoryGrant).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="repo.grants.confirm.confirm"]').exists()).toBe(true)

    revokeRepositoryGrant.mockResolvedValue({ status: 'ok', data: true })
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: [] })
    await wrapper.find('[data-ui="repo.grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    expect(revokeRepositoryGrant).toHaveBeenCalledTimes(1)
    expect(revokeRepositoryGrant).toHaveBeenCalledWith('a')
  })

  it('cancelling the confirmation never calls revoke', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: [GRANT_A] })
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
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: [GRANT_A] })
    revokeRepositoryGrant.mockResolvedValue({ status: 'ok', data: false })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="repo.grants.stale-notice"]').exists()).toBe(true)
  })

  it('surfaces a revokeRepositoryGrant IpcError instead of swallowing it', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: [GRANT_A] })
    revokeRepositoryGrant.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const wrapper = mountPanel()
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.row.revoke"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-ui="repo.grants.confirm.confirm"]').trigger('click')
    await flushPromises()
    const error = wrapper.find('[data-ui="repo.grants.error"]')
    expect(error.exists()).toBe(true)
    expect(error.text()).toContain(IPC_ERROR.message)
  })
})
