import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useSigningStore } from '@/stores/signing'
import { useMessagesStore } from '@/stores/messages'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

beforeEach(() => { setActivePinia(createPinia()); invoke.mockReset() })

describe('signing store', () => {
  it('loads global and effective configuration for the active repository', async () => {
    const value = { global: { format: 'ssh', key: 'fixture', commitSign: true, tagSign: false, gpgProgram: null, sshProgram: null }, effective: { key: { value: 'local', level: 'local' } } }
    invoke.mockResolvedValue(value)
    const signing = useSigningStore()
    await signing.load('/repo')
    expect(invoke).toHaveBeenCalledWith('get_signing_settings', { repoPath: '/repo' })
    expect(signing.value).toEqual(value)
  })

  it('writes a global key and reloads effective state', async () => {
    invoke.mockResolvedValueOnce(undefined).mockResolvedValueOnce({ global: { format: 'ssh' }, effective: null })
    const signing = useSigningStore()
    expect(await signing.set('gpg.format', 'ssh', '/repo')).toBe(true)
    expect(invoke).toHaveBeenNthCalledWith(1, 'set_global_signing_value', { key: 'gpg.format', value: 'ssh' })
    expect(invoke).toHaveBeenNthCalledWith(2, 'get_signing_settings', { repoPath: '/repo' })
  })

  it('journals signing failures', async () => {
    invoke.mockRejectedValue(new Error('fixture failure'))
    const signing = useSigningStore()
    expect(await signing.set('gpg.format', 'ssh', null)).toBe(false)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.severity).toBe('error')
  })

  it('dismisses a signing load failure only after the same repository loads', async () => {
    invoke.mockRejectedValueOnce(new Error('first failed'))
      .mockRejectedValueOnce(new Error('second failed'))
      .mockResolvedValueOnce({ global: {}, effective: null })
    const signing = useSigningStore()
    await signing.load('/first')
    await signing.load('/second')
    await signing.load('/first')
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.key).toBe('["signing-load","/second"]')
  })
})
