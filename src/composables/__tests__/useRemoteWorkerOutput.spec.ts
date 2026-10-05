import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { defineComponent } from 'vue'
import { beforeEach, expect, it, vi } from 'vitest'
import { useRemoteWorkerOutput } from '@/composables/useRemoteWorkerOutput'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'

const mocks = vi.hoisted(() => ({ subscribe: vi.fn(), acknowledge: vi.fn(), register: vi.fn(), close: vi.fn(), channels: [] as { onmessage: (value: unknown) => void }[] }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, Channel: class {
  onmessage = () => undefined
  constructor() { mocks.channels.push(this) }
} }))
vi.mock('@/types/generated/bindings', () => ({ commands: {
  subscribeRemoteWorkerOutput: mocks.subscribe, acknowledgeRemoteWorkerOutput: mocks.acknowledge,
  registerWindow: mocks.register, closeWindow: mocks.close,
} }))
const frame = (sequence: number) => ({ origin: { endpoint: 'remote://repo', sessionId: 'session-123456789', incarnation: 'incarnation-123456', grantId: 'grant-12345678901' }, leaseId: '0123456789abcdef0123456789abcdef', sequence, update: { kind: 'chunk', stream: 'stdout', text: 'worker text' } })
const Host = defineComponent({ setup() { useRemoteWorkerOutput(); return () => null } })
beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  mocks.channels.length = 0
  mocks.register.mockResolvedValue({ status: 'ok', data: null })
  mocks.close.mockResolvedValue({ status: 'ok', data: null })
  mocks.acknowledge.mockResolvedValue({ status: 'ok', data: null })
})

it('arms the private channel before readiness and cumulatively acknowledges filtered consumed frames', async () => {
  const workers = useRemoteWorkersStore()
  const receive = vi.spyOn(workers, 'receive').mockReturnValue(false)
  let ready!: (value: unknown) => void
  mocks.subscribe.mockImplementation(() => new Promise(resolve => { ready = resolve }))
  const wrapper = mount(Host)
  await flushPromises()
  expect(mocks.channels).toHaveLength(1)
  expect(mocks.subscribe).toHaveBeenCalledWith(mocks.channels[0])
  mocks.channels[0]!.onmessage(frame(1))
  expect(workers.ready).toBe(false)
  expect(receive).not.toHaveBeenCalled()
  ready({ status: 'ok', data: { id: 7, unacknowledgedLimit: 64 } })
  await flushPromises()
  expect(workers.ready).toBe(true)
  expect(receive).toHaveBeenCalledTimes(1)
  expect(mocks.acknowledge).toHaveBeenLastCalledWith(7, 1)
  mocks.channels[0]!.onmessage({ ...frame(1), leaseId: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' })
  await flushPromises()
  expect(mocks.acknowledge).toHaveBeenLastCalledWith(7, 2)
  wrapper.unmount()
  mocks.channels[0]!.onmessage(frame(2))
  await flushPromises()
  expect(receive).toHaveBeenCalledTimes(2)
  expect(workers.ready).toBe(false)
})

it('acknowledgement failure retires output and closes the owned native connection', async () => {
  mocks.subscribe.mockResolvedValue({ status: 'ok', data: { id: 8, unacknowledgedLimit: 64 } })
  const wrapper = mount(Host)
  await flushPromises()
  expect(mocks.channels).toHaveLength(1)
  mocks.acknowledge.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'private delivery failed' } })
  mocks.channels[0]!.onmessage(frame(1))
  await flushPromises()
  expect(useRemoteWorkersStore().ready).toBe(false)
  expect(useRemoteWorkersStore().connectionError).toBe('private delivery failed')
  expect(mocks.close).toHaveBeenCalledTimes(1)
  expect(mocks.subscribe).toHaveBeenCalledTimes(1)
  mocks.subscribe.mockResolvedValue({ status: 'ok', data: { id: 18, unacknowledgedLimit: 64 } })
  expect(await useRemoteConnectionsStore().ensureWindowRegistered()).toBe(true)
  await flushPromises()
  expect(useRemoteWorkersStore().ready).toBe(true)
  expect(useRemoteWorkersStore().connectionError).toBeNull()
  expect(mocks.subscribe).toHaveBeenCalledTimes(2)
  wrapper.unmount()
})

it('delivers frame limit evidence without retiring the subscription', async () => {
  const workers = useRemoteWorkersStore()
  const receive = vi.spyOn(workers, 'receive').mockReturnValue(true)
  mocks.subscribe.mockResolvedValue({ status: 'ok', data: { id: 13, unacknowledgedLimit: 64 } })
  const wrapper = mount(Host)
  await flushPromises()
  const evidence = { ...frame(1), update: { kind: 'frameLimitExceeded' } }
  mocks.channels[0]!.onmessage(evidence)
  await flushPromises()
  expect(receive).toHaveBeenCalledWith(evidence)
  expect(mocks.acknowledge).toHaveBeenLastCalledWith(13, 1)
  expect(workers.ready).toBe(true)
  expect(mocks.close).not.toHaveBeenCalled()
  wrapper.unmount()
})

it('bounds pre-readiness frames and does not revive a failed subscription', async () => {
  let ready!: (value: unknown) => void
  mocks.subscribe.mockImplementation(() => new Promise(resolve => { ready = resolve }))
  const wrapper = mount(Host)
  await flushPromises()
  expect(mocks.channels).toHaveLength(1)
  let emitted = 0
  for (let sequence = 1; sequence <= 65; sequence++) { mocks.channels[0]!.onmessage(frame(sequence)); emitted++ }
  expect(emitted).toBeGreaterThan(0)
  expect(mocks.close).toHaveBeenCalledTimes(1)
  ready({ status: 'ok', data: { id: 9, unacknowledgedLimit: 64 } })
  await flushPromises()
  expect(useRemoteWorkersStore().ready).toBe(false)
  expect(mocks.acknowledge).not.toHaveBeenCalled()
  wrapper.unmount()
})

it('resubscribes only after explicit owner registration and fences the retired channel and ACK', async () => {
  mocks.subscribe.mockResolvedValueOnce({ status: 'ok', data: { id: 10, unacknowledgedLimit: 64 } })
    .mockResolvedValueOnce({ status: 'ok', data: { id: 11, unacknowledgedLimit: 64 } })
  let settleOldAck!: (value: unknown) => void
  mocks.acknowledge.mockImplementationOnce(() => new Promise(resolve => { settleOldAck = resolve }))
  const wrapper = mount(Host)
  await flushPromises()
  expect(mocks.channels).toHaveLength(1)
  mocks.channels[0]!.onmessage(frame(1))
  expect(mocks.acknowledge).toHaveBeenLastCalledWith(10, 1)
  const connections = useRemoteConnectionsStore()
  await connections.closeWindow()
  await flushPromises()
  expect(useRemoteWorkersStore().ready).toBe(false)
  expect(mocks.subscribe).toHaveBeenCalledTimes(1)
  expect(await connections.ensureWindowRegistered()).toBe(true)
  await flushPromises()
  expect(mocks.channels).toHaveLength(2)
  expect(useRemoteWorkersStore().ready).toBe(true)
  settleOldAck({ status: 'error', error: { code: 'ipc', message: 'retired acknowledgement' } })
  mocks.channels[0]!.onmessage(frame(2))
  await flushPromises()
  expect(useRemoteWorkersStore().ready).toBe(true)
  expect(mocks.close).toHaveBeenCalledTimes(1)
  mocks.channels[1]!.onmessage(frame(1))
  await flushPromises()
  expect(mocks.acknowledge).toHaveBeenLastCalledWith(11, 1)
  wrapper.unmount()
})

it('refuses to reset delivery debt if a reopened owner returns the previous subscription ID', async () => {
  mocks.subscribe.mockResolvedValue({ status: 'ok', data: { id: 12, unacknowledgedLimit: 64 } })
  const wrapper = mount(Host)
  await flushPromises()
  expect(useRemoteWorkersStore().ready).toBe(true)
  const connections = useRemoteConnectionsStore()
  await connections.closeWindow()
  expect(await connections.ensureWindowRegistered()).toBe(true)
  await flushPromises()
  expect(mocks.subscribe).toHaveBeenCalledTimes(2)
  expect(useRemoteWorkersStore().ready).toBe(false)
  expect(mocks.close).toHaveBeenCalledTimes(2)
  wrapper.unmount()
})
