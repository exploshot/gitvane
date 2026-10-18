import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryGrants } from '@/composables/useRepositoryGrants'
import type { IpcError, RepositoryGrantView } from '@/types/generated/bindings'

const { listRepositoryGrants, revokeRepositoryGrant, openRepository } = vi.hoisted(() => ({
  listRepositoryGrants: vi.fn(), revokeRepositoryGrant: vi.fn(), openRepository: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: { listRepositoryGrants, revokeRepositoryGrant, openRepository } }))

beforeEach(() => {
  setActivePinia(createPinia())
  listRepositoryGrants.mockReset()
  revokeRepositoryGrant.mockReset()
  openRepository.mockReset()
})
afterEach(() => vi.restoreAllMocks())

const GRANT_A = { identity: 'a', canonicalPath: '/repos/a', grantedAtUnixSeconds: 1_700_000_000, active: true, identityChanged: false } as RepositoryGrantView
const GRANT_B = { identity: 'b', canonicalPath: '/repos/b', grantedAtUnixSeconds: 1_700_000_500, active: false, identityChanged: false } as RepositoryGrantView
const EXPECTED_GRANT_COUNT = 2
const IPC_ERROR: IpcError = { code: 'ipc', message: 'refused' }

describe('useRepositoryGrants', () => {
  it('only reloads grants after an explicit successful folder selection', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_B], unreadableCount: 1 } })
    const grants = useRepositoryGrants()
    await grants.load()
    expect(openRepository).not.toHaveBeenCalled()
    openRepository.mockResolvedValueOnce({ status: 'ok', data: null })
    await grants.authorize()
    expect(listRepositoryGrants).toHaveBeenCalledTimes(1)
    expect(grants.unreadableCount.value).toBe(1)
    openRepository.mockResolvedValueOnce({ status: 'error', error: IPC_ERROR })
    await grants.authorize()
    expect(grants.error.value).toEqual(IPC_ERROR)
    expect(grants.grants.value).toEqual([GRANT_B])
    expect(grants.unreadableCount.value).toBe(1)
    openRepository.mockResolvedValueOnce({ status: 'ok', data: { kind: 'local', path: '/repos/b' } })
    listRepositoryGrants.mockResolvedValueOnce({ status: 'ok', data: { grants: [{ ...GRANT_B, active: true }], unreadableCount: 1 } })
    await grants.authorize()
    expect(grants.grants.value[0]?.active).toBe(true)
    expect(listRepositoryGrants).toHaveBeenCalledTimes(2)
    expect(grants.authorizing.value).toBe(false)
    expect(grants.error.value).toBeNull()
  })

  it('loads every grant the backend returns', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_A, GRANT_B], unreadableCount: 0 } })
    const grants = useRepositoryGrants()
    await grants.load()
    await flushPromises()
    expect(grants.grants.value).toHaveLength(EXPECTED_GRANT_COUNT)
    expect(grants.grants.value.map(g => g.identity).sort()).toEqual(['a', 'b'])
    expect(grants.loading.value).toBe(false)
    expect(grants.error.value).toBeNull()
  })

  it('surfaces an IpcError from listRepositoryGrants without swallowing it', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const grants = useRepositoryGrants()
    await grants.load()
    expect(grants.error.value).toEqual(IPC_ERROR)
    expect(grants.grants.value).toEqual([])
  })

  it('surfaces a thrown rejection from listRepositoryGrants', async () => {
    listRepositoryGrants.mockRejectedValue(new Error('transport down'))
    const grants = useRepositoryGrants()
    await grants.load()
    expect(grants.error.value).not.toBeNull()
    expect(grants.error.value?.message).toBe('transport down')
  })

  it('refreshes from the backend after a successful revoke instead of mutating locally', async () => {
    listRepositoryGrants.mockResolvedValueOnce({ status: 'ok', data: { grants: [GRANT_A, GRANT_B], unreadableCount: 0 } })
    listRepositoryGrants.mockResolvedValueOnce({ status: 'ok', data: { grants: [GRANT_B], unreadableCount: 0 } })
    revokeRepositoryGrant.mockResolvedValue({ status: 'ok', data: true })
    const grants = useRepositoryGrants()
    await grants.load()
    const result = await grants.revoke('a')
    expect(result).toBe(true)
    expect(listRepositoryGrants).toHaveBeenCalledTimes(EXPECTED_GRANT_COUNT)
    expect(grants.grants.value.map(g => g.identity)).toEqual(['b'])
    expect(grants.staleIdentity.value).toBeNull()
  })

  it('surfaces a false revoke result as staleness rather than reporting success', async () => {
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_B], unreadableCount: 0 } })
    revokeRepositoryGrant.mockResolvedValue({ status: 'ok', data: false })
    const grants = useRepositoryGrants()
    const result = await grants.revoke('a')
    expect(result).toBe(false)
    expect(grants.staleIdentity.value).toBe('a')
  })

  it('surfaces an IpcError from revokeRepositoryGrant without swallowing it', async () => {
    revokeRepositoryGrant.mockResolvedValue({ status: 'error', error: IPC_ERROR })
    const grants = useRepositoryGrants()
    const result = await grants.revoke('a')
    expect(result).toBe(false)
    expect(grants.error.value).toEqual(IPC_ERROR)
    expect(listRepositoryGrants).not.toHaveBeenCalled()
  })

  it('rejects a second revoke until the active request clears its identity', async () => {
    let resolveRevoke: (value: unknown) => void = () => {}
    revokeRepositoryGrant.mockImplementationOnce(() => new Promise(resolve => { resolveRevoke = resolve }))
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [GRANT_B], unreadableCount: 0 } })
    const grants = useRepositoryGrants()

    const first = grants.revoke('a')
    const second = await grants.revoke('b')

    expect(second).toBe(false)
    expect(revokeRepositoryGrant).toHaveBeenCalledTimes(1)
    expect(grants.revokingIdentity.value).toBe('a')

    resolveRevoke({ status: 'ok', data: true })
    await first
    expect(grants.revokingIdentity.value).toBeNull()
  })
})
