import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRemoteCloneDialog from '@/components/organisms/GcRemoteCloneDialog.vue'
import { REMOTE_CLONE_COPY, REMOTE_CLONE_FAILURE_COPY } from '@/constants/remoteClone'
import { useRemoteCloneStore } from '@/stores/remoteClone'

const commands = vi.hoisted(() => ({ startRemoteClone: vi.fn(), cancelRemoteClone: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const SESSION = 'session_a_1234567'
const INCARNATION = 'incarnation_12345'
const JOB = 'clone-job-fixture-one'
const URL = 'https://example.com/org/repo.git'
const DESTINATION = '/srv/repo'

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })
beforeEach(() => { vi.resetAllMocks() })

function mountDialog() {
  const pinia = createPinia()
  const wrapper = mount(GcRemoteCloneDialog, {
    props: { sessionId: SESSION, incarnation: INCARNATION },
    attachTo: document.body,
    global: { plugins: [pinia], stubs: { teleport: true } },
  })
  return { wrapper, clones: useRemoteCloneStore(pinia) }
}

async function openAndFill(wrapper: ReturnType<typeof mountDialog>['wrapper']) {
  await wrapper.get('[data-ui="remote-clone.trigger"]').trigger('click')
  await wrapper.get('[data-ui="remote-clone.url"]').setValue(URL)
  await wrapper.get('[data-ui="remote-clone.destination"]').setValue(DESTINATION)
}

describe('GcRemoteCloneDialog', () => {
  it('starts a clone from valid form input and shows the running stage', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, clones } = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-clone.start"]').trigger('click')
    await flushPromises()
    expect(commands.startRemoteClone).toHaveBeenCalledWith(SESSION, INCARNATION, expect.objectContaining({ url: URL, destination: DESTINATION }))
    clones.applyProgressFrame({
      jsonrpc: '2.0', protocolVersion: 2, method: 'clone.progress',
      sessionId: SESSION, incarnation: INCARNATION, jobId: JOB, sequence: '1',
      update: { kind: 'progress', value: { stage: 'receiving', completedUnits: 3, totalUnits: 9 } },
    })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-clone.units"]').text()).toBe('(3/9)')
  })

  it('disables the start action until both fields are valid', async () => {
    const { wrapper } = mountDialog()
    await wrapper.get('[data-ui="remote-clone.trigger"]').trigger('click')
    expect(wrapper.get('[data-ui="remote-clone.start"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="remote-clone.url"]').setValue(URL)
    await wrapper.get('[data-ui="remote-clone.destination"]').setValue('relative/not/absolute')
    expect(wrapper.get('[data-ui="remote-clone.start"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="remote-clone.destination"]').setValue(DESTINATION)
    expect(wrapper.get('[data-ui="remote-clone.start"]').attributes('disabled')).toBeUndefined()
  })

  it('shows the refusal message mapped from a typed start error code', async () => {
    commands.startRemoteClone.mockResolvedValue({
      status: 'error',
      error: {
        code: 'remote_clone', message: 'clone url transport is not supported',
        remoteClone: { schemaVersion: 1, code: 'unsupportedTransport' },
      },
    })
    const { wrapper } = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-clone.start"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-clone.start-error"]').text()).toContain('ssh://')
  })

  it('falls back to the raw backend message for an unmapped start error', async () => {
    commands.startRemoteClone.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_clone', message: 'clone refusal variant added after this frontend shipped' },
    })
    const { wrapper } = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-clone.start"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-clone.start-error"]').text())
      .toBe('clone refusal variant added after this frontend shipped')
  })

  it('reaches a terminal failed state with mapped failure copy from a progress frame', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    const { wrapper, clones } = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-clone.start"]').trigger('click')
    await flushPromises()
    clones.applyProgressFrame({
      jsonrpc: '2.0', protocolVersion: 2, method: 'clone.progress',
      sessionId: SESSION, incarnation: INCARNATION, jobId: JOB, sequence: '1',
      update: { kind: 'finished', value: { type: 'failed', failure: 'authenticationRejected', detail: 'bad key' } },
    })
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-clone.terminal"]').text()).toContain(REMOTE_CLONE_FAILURE_COPY.authenticationRejected)
    expect(wrapper.find('[data-ui="remote-clone.cancel"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="remote-clone.terminal-detail"]').text()).toBe('bad key')
  })

  it('cancels a running clone through the store action', async () => {
    commands.startRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, destination: DESTINATION } })
    commands.cancelRemoteClone.mockResolvedValue({ status: 'ok', data: { jobId: JOB, accepted: true } })
    const { wrapper } = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-clone.start"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="remote-clone.cancel"]').trigger('click')
    await flushPromises()
    expect(commands.cancelRemoteClone).toHaveBeenCalledWith(SESSION, INCARNATION, JOB)
    expect(wrapper.get('[data-ui="remote-clone.cancel"]').text()).toBe(REMOTE_CLONE_COPY.cancelling)
  })
})
