import { beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'

import { useMessagesStore } from '@/stores/messages'
import { REMOTE_DIRECTORY_CACHE_LIMIT, useRemoteDirectoryBrowser } from '@/composables/useRemoteDirectoryBrowser'

const mockCommands = vi.hoisted(() => ({ listRemoteDirectory: vi.fn() }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands({ listRemoteDirectory: mockCommands.listRemoteDirectory }) }
})

beforeEach(() => { setActivePinia(createPinia()); mockCommands.listRemoteDirectory.mockReset() })

function listingOf(path: string, names: string[] = []) {
  return {
    schemaVersion: 1,
    path,
    truncated: false,
    entries: names.map(name => ({ name, kind: 'directory' as const, isGitRepository: false })),
  }
}

const COORDS = { host: 'box-96core', user: null, port: 22 }

describe('useRemoteDirectoryBrowser', () => {
  it('lists a directory and exposes its entries and truncation flag', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValue({
      status: 'ok',
      data: { schemaVersion: 1, path: '/home/ada', truncated: true, entries: [{ name: 'project', kind: 'directory', isGitRepository: true }] },
    })
    const browser = useRemoteDirectoryBrowser()
    await browser.list(COORDS, '~')
    expect(browser.state.value).toBe('loaded')
    expect(browser.listing.value?.path).toBe('/home/ada')
    expect(browser.listing.value?.truncated).toBe(true)
    expect(browser.listing.value?.entries).toHaveLength(1)
  })

  it('caches a listing per host+path and never re-issues the ssh round trip for it', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValue({ status: 'ok', data: listingOf('/home/ada', ['a']) })
    const browser = useRemoteDirectoryBrowser()
    await browser.list(COORDS, '/home/ada')
    await browser.list(COORDS, '/home/ada')
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(1)
  })

  it('refreshes a cached directory when the caller requests fresh remote contents', async () => {
    mockCommands.listRemoteDirectory
      .mockResolvedValueOnce({ status: 'ok', data: listingOf('/home/ada', ['old']) })
      .mockResolvedValueOnce({ status: 'ok', data: listingOf('/home/ada', ['old', 'new']) })
    const browser = useRemoteDirectoryBrowser()

    await browser.list(COORDS, '/home/ada')
    await browser.list(COORDS, '/home/ada', { forceRefresh: true })

    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(2)
    expect(browser.listing.value?.entries.length).toBeGreaterThan(0)
    expect(browser.listing.value?.entries.some(entry => entry.name === 'new')).toBe(true)
  })

  it('re-issues the round trip for a different path even under the same host', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValue({ status: 'ok', data: listingOf('/home/ada', []) })
    const browser = useRemoteDirectoryBrowser()
    await browser.list(COORDS, '/home/ada')
    await browser.list(COORDS, '/home/ada/project')
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(2)
  })

  it('evicts least recently used directory listings when the cache reaches its bound', async () => {
    mockCommands.listRemoteDirectory.mockImplementation(async (request: { path: string }) => ({
      status: 'ok', data: listingOf(request.path),
    }))
    const browser = useRemoteDirectoryBrowser()
    const paths = Array.from({ length: REMOTE_DIRECTORY_CACHE_LIMIT + 1 }, (_, index) => `/home/ada/${index}`)
    for (const path of paths) await browser.list(COORDS, path)

    await browser.list(COORDS, paths[paths.length - 1] ?? '')
    await browser.list(COORDS, paths[0] ?? '')

    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(REMOTE_DIRECTORY_CACHE_LIMIT + 2)
  })

  it('discards a slower stale response that resolves after a newer request already landed', async () => {
    let resolveFirst: (value: unknown) => void = () => {}
    mockCommands.listRemoteDirectory
      .mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
      .mockResolvedValueOnce({ status: 'ok', data: listingOf('/home/ada/second', ['newer']) })
    const browser = useRemoteDirectoryBrowser()
    const first = browser.list(COORDS, '/home/ada/first')
    const second = browser.list(COORDS, '/home/ada/second')
    await second
    expect(browser.listing.value?.path).toBe('/home/ada/second')
    resolveFirst({ status: 'ok', data: listingOf('/home/ada/first', ['stale']) })
    await first
    expect(browser.listing.value?.path).toBe('/home/ada/second')
  })

  it('surfaces a typed failure message distinctly for two different failures', async () => {
    const browser = useRemoteDirectoryBrowser()
    mockCommands.listRemoteDirectory.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_directory', message: 'permission denied' },
    })
    await browser.list(COORDS, '/root')
    const first = browser.errorMessage.value
    expect(browser.state.value).toBe('error')

    mockCommands.listRemoteDirectory.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_directory', message: 'connection timed out' },
    })
    await browser.list(COORDS, '/etc/shadow-dir')
    const second = browser.errorMessage.value
    expect(second).not.toBe(first)
    expect(first).toBe('permission denied')
    expect(second).toBe('connection timed out')
  })

  it('clears the previous path while a new listing loads and after it fails', async () => {
    mockCommands.listRemoteDirectory
      .mockResolvedValueOnce({ status: 'ok', data: listingOf('/home', ['alpha']) })
      .mockResolvedValueOnce({
        status: 'error', error: { code: 'remote_directory', message: 'permission denied' },
      })
    const browser = useRemoteDirectoryBrowser()
    await browser.list(COORDS, '/home')
    expect(browser.listing.value?.entries[0]?.name).toBe('alpha')

    const failed = browser.list(COORDS, '/srv')
    expect(browser.listing.value).toBeNull()
    await failed
    expect(browser.state.value).toBe('error')
    expect(browser.errorMessage.value).toBe('permission denied')
    expect(browser.listing.value).toBeNull()
  })

  it('invalidates an in-flight listing when the host changes', async () => {
    let resolveFirst: (value: unknown) => void = () => {}
    mockCommands.listRemoteDirectory.mockImplementationOnce(() => new Promise(resolve => { resolveFirst = resolve }))
    const browser = useRemoteDirectoryBrowser()
    const first = browser.list(COORDS, '~')

    browser.reset()
    expect(browser.listing.value).toBeNull()
    expect(browser.state.value).toBe('idle')

    resolveFirst({ status: 'ok', data: listingOf('/home/old', ['old-host']) })
    await first
    expect(browser.listing.value).toBeNull()
    expect(browser.state.value).toBe('idle')
  })

  it('shows a rejected current request and ignores a rejected stale request', async () => {
    let rejectFirst: (reason: unknown) => void = () => {}
    mockCommands.listRemoteDirectory
      .mockImplementationOnce(() => new Promise((_, reject) => { rejectFirst = reject }))
      .mockRejectedValueOnce(new Error('new host unavailable'))
    const browser = useRemoteDirectoryBrowser()
    const first = browser.list(COORDS, '~')
    browser.reset()
    await browser.list({ ...COORDS, host: 'new-host' }, '~')
    rejectFirst(new Error('old host unavailable'))
    await first

    expect(browser.state.value).toBe('error')
    expect(browser.errorMessage.value).toBe('new host unavailable')
    expect(browser.errorCode.value).toBe('ipc')
  })

  it('withdraws a settled failure message when the browser resets for a changed path', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_directory', message: '/home/ada/project does not exist' },
    })
    const browser = useRemoteDirectoryBrowser()
    await browser.list(COORDS, '/home/ada/project')
    const messages = useMessagesStore()
    expect(messages.items.filter(item => item.severity === 'error')).toHaveLength(1)

    browser.reset()

    expect(messages.items.filter(item => item.severity === 'error')).toHaveLength(0)
  })

  it('names the requested path in the failure it publishes and drops it when a newer path is listed', async () => {
    mockCommands.listRemoteDirectory.mockImplementation(async (request: { path: string }) => ({
      status: 'error', error: { code: 'remote_directory', message: `${request.path} does not exist` },
    }))
    const browser = useRemoteDirectoryBrowser()
    const messages = useMessagesStore()
    await browser.list(COORDS, '/home/ada/project')
    await browser.list(COORDS, '/home/ada/projects')

    expect(messages.items.filter(item => item.severity === 'error').map(item => item.text))
      .toEqual(['/home/ada/projects does not exist'])
  })
})
