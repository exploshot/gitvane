import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcSettingsSandboxing from '@/components/organisms/GcSettingsSandboxing.vue'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { GUEST_LAYER_JOB_KEYS, GUEST_LAYER_ROWS } from '@/constants/settings'
import { useGuestLayersStore } from '@/stores/guestLayers'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'

const commands = vi.hoisted(() => ({
  issueJobSequence: vi.fn(),
  getJobProgress: vi.fn(),
  getAgentSettingsStatus: vi.fn(),
  getGuestLayerStatus: vi.fn(),
  fetchGuestLayer: vi.fn(),
  removeGuestLayer: vi.fn(),
  pruneGuestLayers: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/utils/jobId', async importOriginal => await importOriginal())

const statuses = [
  { name: 'base', installed: true, corrupt: false, fetching: false, sha256: 'a', bytes: 12,
    version: 'sha256:base', shippedBytes: 12, installedBytes: 12, pinnedDigest: 'base-pin' },
  { name: 'codex', installed: false, corrupt: false, fetching: false, sha256: null, bytes: null,
    version: '1', shippedBytes: 20, installedBytes: null, pinnedDigest: 'codex-pin' },
  { name: 'claude-code', installed: false, corrupt: true, fetching: false, sha256: 'old', bytes: 22,
    version: '2', shippedBytes: 24, installedBytes: 22, pinnedDigest: 'claude-pin' },
  { name: 'rust-toolchain', installed: true, corrupt: false, fetching: false, sha256: 'd', bytes: 30,
    version: '3', shippedBytes: 30, installedBytes: 30, pinnedDigest: 'rust-pin' },
]

let jobSequence = 0
const JOB_ISSUANCE_FAILURE = 'job sequence unavailable'
const BASE_IN_USE_MESSAGE = 'guest base image in use'
const LAYER_IN_USE_MESSAGE = 'guest layer in use'

beforeEach(() => {
  vi.clearAllMocks()
  jobSequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: {
    job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null,
  } }))
  commands.getAgentSettingsStatus.mockResolvedValue({ status: 'ok', data: {
    codexInstalled: true, claudeCodeInstalled: true, effectiveBackend: 'microVm',
    fallbackReason: null, mcpEndpointEnabled: false, mcpEndpointAddress: null,
  } })
  commands.getGuestLayerStatus.mockResolvedValue({ status: 'ok', data: statuses })
  commands.fetchGuestLayer.mockResolvedValue({ status: 'ok', data: statuses[0] })
  commands.removeGuestLayer.mockResolvedValue({ status: 'ok', data: 1 })
  commands.pruneGuestLayers.mockResolvedValue({ status: 'ok', data: 1 })
})

function render() {
  const pinia = createPinia()
  return { wrapper: mount(GcSettingsSandboxing, { global: { plugins: [pinia], stubs: { GcSettingsUserLayers: true } } }), pinia }
}

describe('guest image settings', () => {
  it('lists the base and every layer with installed, absent and digest mismatch states', async () => {
    const { wrapper } = render()
    await flushPromises()
    const rows = wrapper.findAll('[data-guest-layer]')
    expect(rows.length).toBeGreaterThanOrEqual(3)
    expect(rows).toHaveLength(GUEST_LAYER_ROWS.length)
    expect(rows.map(row => row.attributes('data-guest-layer'))).toEqual(GUEST_LAYER_ROWS.map(row => row.name))
    expect(wrapper.get('[data-guest-layer="base"]').text()).toContain('Installed')
    expect(wrapper.get('[data-guest-layer="codex"]').text()).toContain('Absent')
    expect(wrapper.get('[data-guest-layer="claude-code"]').text()).toContain('Digest mismatch')
    expect(wrapper.get('[data-guest-layer="codex"]').text()).toContain('codex-pin')
    expect(wrapper.get('[data-guest-layer="codex"]').text()).toContain('20 B')
  })

  it('shows fetching while a layer fetch runs, then refreshes status', async () => {
    let finish: ((value: unknown) => void) | undefined
    commands.fetchGuestLayer.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const { wrapper, pinia } = render()
    await flushPromises()
    commands.getGuestLayerStatus.mockResolvedValueOnce({ status: 'ok', data: statuses.map(item =>
      item.name === 'base' || item.name === 'codex' ? { ...item, fetching: true } : item) })
    await wrapper.get('[data-guest-layer-fetch="codex"]').trigger('click')
    expect(useGuestLayersStore(pinia).stateFor('codex')).toBe('fetching')
    expect(wrapper.get('[data-guest-layer="codex"]').text()).toContain('Fetching')
    const jobs = useBackgroundTasksStore(pinia).tasks.filter(task => task.kind === 'guest-layer')
    expect(jobs.length).toBeGreaterThan(0)
    expect(jobs.some(job => job.outcome === null)).toBe(true)
    await useGuestLayersStore(pinia).load()
    expect(commands.getGuestLayerStatus).toHaveBeenCalledTimes(2)
    expect(useGuestLayersStore(pinia).stateFor('base')).toBe('fetching')
    expect(useGuestLayersStore(pinia).stateFor('codex')).toBe('fetching')
    expect(wrapper.get('[data-guest-layer="codex"]').text()).toContain('Fetching')
    finish?.({ status: 'ok', data: statuses[1] })
    await flushPromises()
    expect(commands.getGuestLayerStatus).toHaveBeenCalledTimes(3)
    expect(useGuestLayersStore(pinia).stateFor('codex')).toBe('absent')
  })

  it('polls the same fetch job that Settings passes to the IPC command', async () => {
    let finish: ((value: unknown) => void) | undefined
    commands.fetchGuestLayer.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const { wrapper, pinia } = render()
    await flushPromises()
    await wrapper.get('[data-guest-layer-fetch="codex"]').trigger('click')
    await vi.waitFor(() => expect(commands.fetchGuestLayer).toHaveBeenCalledTimes(1))
    const job = commands.fetchGuestLayer.mock.calls[0]?.[1]
    expect(job).toEqual({ queryKey: `${GUEST_LAYER_JOB_KEYS.fetch}:codex`, sequence: expect.any(Number) })
    await vi.waitFor(() => expect(commands.getJobProgress).toHaveBeenCalledWith(job))
    const running = useBackgroundTasksStore(pinia).tasks.filter(task => task.kind === 'guest-layer' && task.outcome === null)
    expect(running.length).toBeGreaterThanOrEqual(1)
    expect(running.some(task => task.job?.sequence === job.sequence)).toBe(true)
    finish?.({ status: 'ok', data: statuses[1] })
    await flushPromises()
  })

  it('keeps Fetching when a status read returns an old installed state during a Settings fetch', async () => {
    let finish: ((value: unknown) => void) | undefined
    let finishStatus: ((value: unknown) => void) | undefined
    commands.fetchGuestLayer.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const { wrapper, pinia } = render()
    await flushPromises()
    commands.getGuestLayerStatus.mockReturnValueOnce(new Promise(resolve => { finishStatus = resolve }))
    await wrapper.get('[data-guest-layer-fetch="rust-toolchain"]').trigger('click')
    const layers = useGuestLayersStore(pinia)
    expect(layers.stateFor('rust-toolchain')).toBe('fetching')
    await vi.waitFor(() => expect(commands.fetchGuestLayer).toHaveBeenCalledTimes(1))
    expect(commands.getGuestLayerStatus).toHaveBeenCalledTimes(1)
    const refresh = layers.load()
    await vi.waitFor(() => expect(commands.getGuestLayerStatus).toHaveBeenCalledTimes(2))
    finishStatus?.({ status: 'ok', data: statuses })
    await refresh
    await flushPromises()
    expect(layers.stateFor('rust-toolchain')).toBe('fetching')
    expect(wrapper.get('[data-guest-layer="rust-toolchain"]').text()).toContain('Fetching')
    finish?.({ status: 'ok', data: statuses[3] })
    await flushPromises()
    expect(commands.getGuestLayerStatus).toHaveBeenCalledTimes(3)
    expect(layers.pendingFetch).toBeNull()
    expect(layers.stateFor('rust-toolchain')).toBe('installed')
    expect(wrapper.get('[data-guest-layer="rust-toolchain"]').text()).toContain('Installed')
  })

  it('shows a fetch started outside Settings from the shared status', async () => {
    commands.getGuestLayerStatus.mockResolvedValueOnce({ status: 'ok', data: statuses.map(item =>
      item.name === 'codex' ? { ...item, fetching: true } : item) })
    const { wrapper } = render()
    await flushPromises()
    const rows = wrapper.findAll('[data-guest-layer]')
    expect(rows.length).toBeGreaterThanOrEqual(3)
    expect(wrapper.get('[data-guest-layer="codex"]').text()).toContain('Fetching')
  })

  it('runs fetch, update, remove, remove all and prune through the same commands', async () => {
    const { wrapper } = render()
    await flushPromises()
    await wrapper.get('[data-guest-layer-fetch="codex"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-guest-layer-fetch="base"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-guest-layer-remove="base"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-guest-layer-remove-all]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-guest-layer-prune]').trigger('click')
    await flushPromises()
    expect(commands.getGuestLayerStatus.mock.calls.length).toBeGreaterThanOrEqual(1)
    expect(commands.getGuestLayerStatus.mock.calls[0]?.[0]).toEqual({ queryKey: GUEST_LAYER_JOB_KEYS.status, sequence: expect.any(Number) })
    expect(commands.fetchGuestLayer).toHaveBeenNthCalledWith(1, 'codex', { queryKey: `${GUEST_LAYER_JOB_KEYS.fetch}:codex`, sequence: expect.any(Number) })
    expect(commands.fetchGuestLayer).toHaveBeenNthCalledWith(2, 'base', { queryKey: `${GUEST_LAYER_JOB_KEYS.fetch}:base`, sequence: expect.any(Number) })
    expect(commands.removeGuestLayer).toHaveBeenNthCalledWith(1, 'base', { queryKey: `${GUEST_LAYER_JOB_KEYS.remove}:base`, sequence: expect.any(Number) })
    expect(commands.removeGuestLayer).toHaveBeenNthCalledWith(2, null, { queryKey: GUEST_LAYER_JOB_KEYS.removeAll, sequence: expect.any(Number) })
    expect(commands.pruneGuestLayers).toHaveBeenCalledWith({ queryKey: GUEST_LAYER_JOB_KEYS.prune, sequence: expect.any(Number) })
  })

  it('can remove interrupted staging bytes when every indexed layer is absent', async () => {
    commands.getGuestLayerStatus.mockResolvedValue({ status: 'ok', data: statuses.map(layer => ({
      ...layer, installed: false, corrupt: false, installedBytes: null,
    })) })
    const { wrapper } = render()
    await flushPromises()
    const removeAll = wrapper.get('[data-guest-layer-remove-all]')
    expect(removeAll.attributes('disabled')).toBeUndefined()
    await removeAll.trigger('click')
    await flushPromises()
    expect(commands.removeGuestLayer).toHaveBeenCalledWith(null, {
      queryKey: GUEST_LAYER_JOB_KEYS.removeAll, sequence: expect.any(Number),
    })
  })

  it.each([
    { action: 'status', run: (layers: ReturnType<typeof useGuestLayersStore>) => layers.load(), command: commands.getGuestLayerStatus },
    { action: 'fetch', run: (layers: ReturnType<typeof useGuestLayersStore>) => layers.fetch('codex'), command: commands.fetchGuestLayer },
    { action: 'remove', run: (layers: ReturnType<typeof useGuestLayersStore>) => layers.remove('base'), command: commands.removeGuestLayer },
    { action: 'remove all', run: (layers: ReturnType<typeof useGuestLayersStore>) => layers.removeAll(), command: commands.removeGuestLayer },
    { action: 'prune', run: (layers: ReturnType<typeof useGuestLayersStore>) => layers.prune(), command: commands.pruneGuestLayers },
  ])('reports $action job ID failures in the message centre and Background jobs', async ({ run, command }) => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const layers = useGuestLayersStore(pinia)
    await layers.load()
    const before = command.mock.calls.length
    commands.issueJobSequence.mockRejectedValueOnce(new Error(JOB_ISSUANCE_FAILURE))
    await run(layers)
    await flushPromises()
    expect(command).toHaveBeenCalledTimes(before)
    const messages = useMessagesStore(pinia).items.filter(item => item.severity === 'error' && item.text.includes(JOB_ISSUANCE_FAILURE))
    const failures = useBackgroundTasksStore(pinia).failures.filter(item => item.message.includes(JOB_ISSUANCE_FAILURE))
    expect(messages).toHaveLength(1)
    expect(messages[0]?.action).toBeDefined()
    expect(failures).toHaveLength(1)
    expect(failures[0]?.retry).not.toBeNull()
    expect(useToastStore(pinia).items.filter(item => item.kind === 'error' && item.message.includes(JOB_ISSUANCE_FAILURE))).toHaveLength(0)
    const failure = messages[0]
    if (failure === undefined) throw new Error('Missing guest layer failure')
    await useMessagesStore(pinia).act(failure.id)
    await flushPromises()
    expect(command).toHaveBeenCalledTimes(before + 1)
    expect(useMessagesStore(pinia).items.filter(item => item.text.includes(JOB_ISSUANCE_FAILURE))).toHaveLength(0)
  })

  it('shows an unavailable state and sends failures to the message centre', async () => {
    commands.getGuestLayerStatus.mockRejectedValueOnce({ code: 'microvm_guest_layer_unavailable', message: 'cache missing' })
    const { wrapper, pinia } = render()
    await flushPromises()
    const rows = wrapper.findAll('[data-guest-layer]')
    expect(rows.length).toBeGreaterThanOrEqual(3)
    expect(rows).toHaveLength(GUEST_LAYER_ROWS.length)
    expect(rows.every(row => row.text().includes('Unavailable'))).toBe(true)
    expect(wrapper.text()).not.toContain('cache missing')
    expect(useMessagesStore(pinia).items.some(item => item.severity === 'error')).toBe(true)
  })

  it('reports action errors only through the message centre', async () => {
    commands.fetchGuestLayer.mockResolvedValueOnce({ status: 'error', error: {
      code: 'microvm_guest_layer_unavailable', message: 'release missing',
    } })
    const { wrapper, pinia } = render()
    await flushPromises()
    await wrapper.get('[data-guest-layer-fetch="codex"]').trigger('click')
    await flushPromises()
    expect(wrapper.text()).not.toContain('release missing')
    expect(useMessagesStore(pinia).items.some(item => item.text.includes('release missing'))).toBe(true)
  })

  it('keeps base removal pending through repeated contention and uses a new job for each retry', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      for (let attempt = 0; attempt < TRANSIENT_READ_RETRY.attempts + 1; attempt += 1) {
        commands.removeGuestLayer.mockResolvedValueOnce({ status: 'error', error: {
          code: 'microvm_guest_base_view_in_use', message: BASE_IN_USE_MESSAGE,
        } })
      }
      const { wrapper, pinia } = render()
      await flushPromises()
      await wrapper.get('[data-guest-layer-remove="base"]').trigger('click')
      await flushPromises()
      for (let attempt = 1; attempt <= TRANSIENT_READ_RETRY.attempts + 1; attempt += 1) {
        expect(commands.removeGuestLayer).toHaveBeenCalledTimes(attempt)
        expect(useMessagesStore(pinia).items.filter(item => item.text.includes(BASE_IN_USE_MESSAGE))).toHaveLength(0)
        expect(useBackgroundTasksStore(pinia).failures.filter(item => item.message.includes(BASE_IN_USE_MESSAGE))).toHaveLength(0)
        await vi.advanceTimersByTimeAsync(attempt >= TRANSIENT_READ_RETRY.attempts
          ? TRANSIENT_READ_RETRY.waitDelayMs
          : TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1))
      }
      await flushPromises()
      const jobs = commands.removeGuestLayer.mock.calls.map(([, job]) => job.sequence)
      expect(jobs).toHaveLength(TRANSIENT_READ_RETRY.attempts + 2)
      expect(new Set(jobs).size).toBe(jobs.length)
      expect(useGuestLayersStore(pinia).pending).toBeNull()
      expect(useMessagesStore(pinia).items.filter(item => item.text.includes(BASE_IN_USE_MESSAGE))).toHaveLength(0)
      expect(useBackgroundTasksStore(pinia).failures.filter(item => item.message.includes(BASE_IN_USE_MESSAGE))).toHaveLength(0)
      expect(useToastStore(pinia).items).toHaveLength(0)
      expect(wrapper.text()).not.toContain(BASE_IN_USE_MESSAGE)
    } finally { vi.useRealTimers() }
  })

  it.each([
    { name: 'one', selector: '[data-guest-layer-remove="rust-toolchain"]', argument: 'rust-toolchain' },
    { name: 'all', selector: '[data-guest-layer-remove-all]', argument: null },
  ])('retries in-use optional layer removal from remove $name without a failure', async ({ selector, argument }) => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      commands.removeGuestLayer.mockResolvedValueOnce({ status: 'error', error: {
        code: 'microvm_guest_layer_in_use', message: LAYER_IN_USE_MESSAGE,
      } })
      const { wrapper, pinia } = render()
      await flushPromises()
      await wrapper.get(selector).trigger('click')
      await flushPromises()
      expect(commands.removeGuestLayer).toHaveBeenCalledWith(argument, {
        queryKey: argument === null ? GUEST_LAYER_JOB_KEYS.removeAll : `${GUEST_LAYER_JOB_KEYS.remove}:${argument}`, sequence: expect.any(Number),
      })
      expect(useMessagesStore(pinia).items.filter(item => item.text.includes(LAYER_IN_USE_MESSAGE))).toHaveLength(0)
      expect(useBackgroundTasksStore(pinia).failures.filter(item => item.message.includes(LAYER_IN_USE_MESSAGE))).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      await flushPromises()
      expect(commands.removeGuestLayer).toHaveBeenCalledTimes(2)
      expect(useGuestLayersStore(pinia).pending).toBeNull()
      expect(useMessagesStore(pinia).items.filter(item => item.text.includes(LAYER_IN_USE_MESSAGE))).toHaveLength(0)
      expect(useBackgroundTasksStore(pinia).failures.filter(item => item.message.includes(LAYER_IN_USE_MESSAGE))).toHaveLength(0)
      expect(useToastStore(pinia).items).toHaveLength(0)
      expect(wrapper.text()).not.toContain(LAYER_IN_USE_MESSAGE)
    } finally { vi.useRealTimers() }
  })
})
