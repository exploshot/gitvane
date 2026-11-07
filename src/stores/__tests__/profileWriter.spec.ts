import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { PROFILE_WRITER_COPY, PROFILE_WRITER_MESSAGE_KEY, PROFILE_WRITER_POLL_INTERVAL_MS,
  PROFILE_WRITER_REFRESH_FAILURE_KEY } from '@/constants/profileWriter'
import { useMessagesStore } from '@/stores/messages'
import { useProfileWriterStore } from '@/stores/profileWriter'
import type { ProfileWriterState } from '@/types/generated/bindings'
import { commands } from '@/types/generated/bindings'

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
})

function reply(...states: ProfileWriterState[]): void {
  const spy = vi.spyOn(commands, 'getProfileWriterState')
  for (const data of states) spy.mockResolvedValueOnce({ status: 'ok', data })
}

function stateMessages(pinia: ReturnType<typeof createPinia>): string[] {
  return useMessagesStore(pinia).items.filter(item => item.key === PROFILE_WRITER_MESSAGE_KEY).map(item => item.text)
}

describe('profile writer store', () => {
  it('stays silent while the profile has no peer', async () => {
    const pinia = createPinia()
    const store = useProfileWriterStore(pinia)
    reply({ kind: 'alone' }, { kind: 'alone' })
    await store.refresh()
    await store.refresh()
    expect(store.state).toEqual({ kind: 'alone' })
    expect(commands.getProfileWriterState).toHaveBeenCalledTimes(2)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it('publishes one message per transition and none for a repeated state', async () => {
    const pinia = createPinia()
    const store = useProfileWriterStore(pinia)
    const sequence: ProfileWriterState[] = [
      { kind: 'alone' },
      { kind: 'daemonPeer' },
      { kind: 'daemonPeer' },
      { kind: 'unknown', cause: 'socketUnreadable' },
      { kind: 'unknown', cause: 'probeTimedOut' },
      { kind: 'alone' },
    ]
    reply(...sequence)
    for (const _ of sequence) await store.refresh()
    const expected = [sequence[1], sequence[3], sequence[4], sequence[5]]
      .map(state => PROFILE_WRITER_COPY.transition(state))
    const published = stateMessages(pinia)
    expect(expected).toHaveLength(4)
    expect(published).toHaveLength(expected.length)
    expect([...published].reverse()).toEqual(expected)
  })

  it('publishes the first observation when a peer already exists', async () => {
    const pinia = createPinia()
    const store = useProfileWriterStore(pinia)
    reply({ kind: 'unknown', cause: 'untrustedRuntime' })
    await store.refresh()
    const [message] = useMessagesStore(pinia).items
    expect(message.severity).toBe('warning')
    expect(message.text).toBe(PROFILE_WRITER_COPY.transition({ kind: 'unknown', cause: 'untrustedRuntime' }))
  })

  it('reports a failed read to the message centre and keeps the last state', async () => {
    const pinia = createPinia()
    const store = useProfileWriterStore(pinia)
    reply({ kind: 'daemonPeer' })
    await store.refresh()
    vi.spyOn(commands, 'getProfileWriterState').mockResolvedValueOnce({
      status: 'error',
      error: { code: 'ipc', message: 'socket closed' },
    } as never)
    await store.refresh()
    expect(store.state).toEqual({ kind: 'daemonPeer' })
    const failures = useMessagesStore(pinia).items.filter(item => item.key === PROFILE_WRITER_REFRESH_FAILURE_KEY)
    expect(failures).toHaveLength(1)
    expect(failures[0].severity).toBe('error')
    expect(failures[0].text).toBe(PROFILE_WRITER_COPY.refreshFailed)
  })

  it('polls on the interval until stopped', async () => {
    vi.useFakeTimers()
    const store = useProfileWriterStore(createPinia())
    vi.spyOn(commands, 'getProfileWriterState').mockResolvedValue({ status: 'ok', data: { kind: 'alone' } })
    store.start()
    store.start()
    await vi.advanceTimersByTimeAsync(PROFILE_WRITER_POLL_INTERVAL_MS * 2)
    expect(commands.getProfileWriterState).toHaveBeenCalledTimes(3)
    store.stop()
    await vi.advanceTimersByTimeAsync(PROFILE_WRITER_POLL_INTERVAL_MS * 2)
    expect(commands.getProfileWriterState).toHaveBeenCalledTimes(3)
  })

  it('keeps one refresh in flight and ignores ticks while it is pending', async () => {
    vi.useFakeTimers()
    const store = useProfileWriterStore(createPinia())
    let settle: (value: { status: 'ok'; data: ProfileWriterState }) => void = () => {}
    const pending = new Promise<{ status: 'ok'; data: ProfileWriterState }>(resolve => { settle = resolve })
    const spy = vi.spyOn(commands, 'getProfileWriterState').mockReturnValueOnce(pending)
      .mockResolvedValue({ status: 'ok', data: { kind: 'daemonPeer' } })
    store.start()
    await vi.advanceTimersByTimeAsync(PROFILE_WRITER_POLL_INTERVAL_MS * 3)
    expect(spy).toHaveBeenCalledTimes(1)
    expect(store.state).toBeNull()
    settle({ status: 'ok', data: { kind: 'alone' } })
    await vi.advanceTimersByTimeAsync(0)
    expect(store.state).toEqual({ kind: 'alone' })
    await vi.advanceTimersByTimeAsync(PROFILE_WRITER_POLL_INTERVAL_MS)
    expect(spy).toHaveBeenCalledTimes(2)
    expect(store.state).toEqual({ kind: 'daemonPeer' })
    store.stop()
  })
})
