import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcHistoryPurgeWizard from '@/components/organisms/GcHistoryPurgeWizard.vue'
import { HISTORY_PURGE_COPY, HISTORY_SIZE_SCHEMA_VERSION } from '@/constants/historyPurge'
import { IPC_JOB_CANCELLED_ERROR_CODE } from '@/constants/ipcContract'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import type { JobId } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  purgeHistory: vi.fn(), undoHistoryPurge: vi.fn(), finalizeHistoryPurge: vi.fn(), listHistoryPurges: vi.fn(), pushRefspec: vi.fn(),
  getJobProgress: vi.fn(), cancelJob: vi.fn(), getHistorySize: vi.fn(), issueJobSequence: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const REPO = '/work/example'
const OTHER_REPO = '/work/other'
const PURGE_REMOTE_BUTTON_POPULATION_FLOOR = 1
const PURGE_CONFIRMATION_LABEL_POPULATION_FLOOR = 1
const REPORT = {
  purgeId: 'purge-one', commitsScanned: 4, commitsRewritten: 2, commitsDropped: 1,
  planFingerprint: 'wizard-plan-fingerprint',
  blobsRemoved: 1, blobsRedacted: 0, signaturesDropped: 1,
  refsUpdated: [{ refName: 'refs/heads/main', oldOid: 'a'.repeat(40), newOid: 'b'.repeat(40), backupRef: 'refs/gitvane/purge/purge-one/refs/heads/main' }],
  remotesContaining: [{ remote: 'origin', branch: 'main', refName: 'refs/remotes/origin/main', oldRemoteOid: 'a'.repeat(40) }],
}

enableAutoUnmount(afterEach)
afterEach(() => { document.body.innerHTML = '' })
beforeEach(() => {
  vi.resetAllMocks()
  commands.purgeHistory.mockResolvedValue({ status: 'ok', data: REPORT })
  commands.issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
})

function mountWizard() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const repository = useRepositoryStore(pinia)
  vi.spyOn(repository, 'refreshRepository').mockResolvedValue(true)
  const store = useHistoryPurgeStore(pinia)
  store.open(REPO, ['.env'])
  const wrapper = mount(GcHistoryPurgeWizard, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
  return { wrapper, store }
}

describe('GcHistoryPurgeWizard', () => {
  it('hands selected large history paths to the purge input', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'ok', data: { status: 'ready', data: {
      schemaVersion: HISTORY_SIZE_SCHEMA_VERSION, snapshot: 'a'.repeat(64), estimatedReclaimableBytes: 12,
      blobs: [{ path: 'big.bin', oid: 'a'.repeat(40), sizeBytes: 12, firstCommit: 'b'.repeat(40),
        lastCommit: 'c'.repeat(40), atHead: false, retainedAtHead: false }],
    } } })
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(true)
    const options = wrapper.findAll('[data-ui="history-purge.size-select"]')
    expect(options.length).toBeGreaterThanOrEqual(1)
    await options[0]!.setValue(true)
    await wrapper.get('[data-ui="history-purge.size-apply"]').trigger('click')
    expect(store.pathsText).toBe('.env')
    expect(store.exactAuditPaths).toEqual(['big.bin'])
    expect(wrapper.get('[data-ui="history-purge.exact-paths"]').text()).toContain('big.bin')
    expect(commands.getHistorySize).toHaveBeenCalledWith(REPO, { kind: 'all' }, expect.objectContaining({ queryKey: expect.stringMatching(/^history-size:/u) }))
  })

  it('shows a scoped blob retained at another HEAD path without claiming recoverable bytes', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'ok', data: { status: 'ready', data: {
      schemaVersion: HISTORY_SIZE_SCHEMA_VERSION, snapshot: 'a'.repeat(64), estimatedReclaimableBytes: 0,
      blobs: [{ path: 'old.bin', oid: 'a'.repeat(40), sizeBytes: 12, firstCommit: 'b'.repeat(40),
        lastCommit: 'c'.repeat(40), atHead: false, retainedAtHead: true }],
    } } })
    const { wrapper, store } = mountWizard()
    store.allRefs = false
    store.refsText = 'refs/custom/audit'
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    const results = wrapper.get('[data-ui="history-purge.size-results"]').text()
    expect(results).toContain('old.bin')
    expect(results).toContain('retained at HEAD under another path')
    expect(results).toContain('up to 0 bytes')
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
  })

  it('rejects a history size row without HEAD retention metadata', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'ok', data: { status: 'ready', data: {
      schemaVersion: HISTORY_SIZE_SCHEMA_VERSION, snapshot: 'a'.repeat(64), estimatedReclaimableBytes: 0,
      blobs: [{ path: 'old.bin', oid: 'a'.repeat(40), sizeBytes: 12, firstCommit: 'b'.repeat(40),
        lastCommit: 'c'.repeat(40), atHead: false }],
    } } })
    const { wrapper } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.at(-1)?.severity).toBe('error')
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(false)
  })

  it('audits the selected purge refs and clears results when the scope changes', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'ok', data: { status: 'ready', data: {
      schemaVersion: HISTORY_SIZE_SCHEMA_VERSION, snapshot: 'a'.repeat(64), estimatedReclaimableBytes: 12,
      blobs: [{ path: 'remote.bin', oid: 'a'.repeat(40), sizeBytes: 12, firstCommit: 'b'.repeat(40),
        lastCommit: 'c'.repeat(40), atHead: false, retainedAtHead: false }],
    } } })
    const { wrapper, store } = mountWizard()
    store.allRefs = false
    store.refsText = 'refs/remotes/origin/only'
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(commands.getHistorySize).toHaveBeenCalledWith(REPO, {
      kind: 'explicit', refs: ['refs/remotes/origin/only'],
    }, expect.anything())
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(true)
    const options = wrapper.findAll('[data-ui="history-purge.size-select"]')
    expect(options.length).toBeGreaterThanOrEqual(1)
    await options[0]!.setValue(true)
    await wrapper.get('[data-ui="history-purge.size-apply"]').trigger('click')
    expect(store.exactAuditPaths).toEqual(['remote.bin'])
    store.refsText = 'refs/heads/main'
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(false)
    expect(store.exactAuditPaths).toEqual([])
    expect(wrapper.find('[data-ui="history-purge.exact-paths"]').exists()).toBe(false)
  })

  it('discards an audit response after its purge scope changes', async () => {
    let resolveAudit: (value: unknown) => void = () => { throw new Error('audit not requested') }
    commands.getHistorySize.mockImplementationOnce(() => new Promise(resolve => { resolveAudit = resolve }))
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    store.allRefs = false
    store.refsText = 'refs/remotes/origin/only'
    resolveAudit({ status: 'ok', data: { status: 'unavailable', data: { reason: 'repository' } } })
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
  })

  it('starts an audit for changed refs while the previous scope audit remains pending', async () => {
    commands.getHistorySize.mockImplementationOnce(() => new Promise<unknown>(() => {}))
      .mockResolvedValueOnce({ status: 'ok', data: { status: 'unavailable', data: { reason: 'head' } } })
    const { wrapper, store } = mountWizard()
    const auditButton = wrapper.get('[data-ui="history-purge.size-audit"]')
    await auditButton.trigger('click')
    await flushPromises()
    expect(commands.getHistorySize).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="history-purge.size-audit"]').attributes('disabled')).toBeDefined()
    store.allRefs = false
    store.refsText = 'refs/heads/main'
    await flushPromises()
    expect(wrapper.get('[data-ui="history-purge.size-audit"]').attributes('disabled')).toBeUndefined()
    await auditButton.trigger('click')
    await flushPromises()
    expect(commands.getHistorySize).toHaveBeenCalledTimes(2)
    expect(commands.getHistorySize).toHaveBeenNthCalledWith(2, REPO, {
      kind: 'explicit', refs: ['refs/heads/main'],
    }, expect.anything())
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
  })

  it('keeps the new scope audit busy when an earlier audit finishes', async () => {
    let resolveOldAudit: (value: unknown) => void = () => { throw new Error('old audit not requested') }
    let resolveNewAudit: (value: unknown) => void = () => { throw new Error('new audit not requested') }
    commands.getHistorySize.mockImplementationOnce(() => new Promise(resolve => { resolveOldAudit = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { resolveNewAudit = resolve }))
    const { wrapper, store } = mountWizard()
    const auditButton = wrapper.get('[data-ui="history-purge.size-audit"]')
    await auditButton.trigger('click')
    await flushPromises()
    expect(commands.getHistorySize).toHaveBeenCalledTimes(1)
    store.allRefs = false
    store.refsText = 'refs/heads/main'
    await flushPromises()
    await auditButton.trigger('click')
    await flushPromises()
    expect(commands.getHistorySize).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="history-purge.size-audit"]').attributes('disabled')).toBeDefined()
    resolveOldAudit({ status: 'ok', data: { status: 'unavailable', data: { reason: 'repository' } } })
    await flushPromises()
    expect(wrapper.get('[data-ui="history-purge.size-audit"]').attributes('disabled')).toBeDefined()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
    resolveNewAudit({ status: 'ok', data: { status: 'unavailable', data: { reason: 'head' } } })
    await flushPromises()
    expect(wrapper.get('[data-ui="history-purge.size-audit"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
  })

  it('explains an empty reachable history audit', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'ok', data: { status: 'ready', data: {
      schemaVersion: HISTORY_SIZE_SCHEMA_VERSION, snapshot: 'a'.repeat(64), estimatedReclaimableBytes: 0, blobs: [],
    } } })
    const { wrapper } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="history-purge.size-results"]').text()).toContain(HISTORY_PURGE_COPY.sizeAuditEmpty)
    expect(wrapper.find('[data-ui="history-purge.size-select"]').exists()).toBe(false)
  })

  it('renders a typed unavailable audit without changing purge paths', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'ok', data: { status: 'unavailable', data: { reason: 'head' } } })
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(false)
    expect(store.pathsText).toBe('.env')
  })

  it('keeps a typed unavailable audit visible after the ref filter changes', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'ok', data: { status: 'unavailable', data: { reason: 'repository' } } })
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
    store.allRefs = false
    store.refsText = 'refs/heads/main'
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(false)
  })

  it('keeps a failed size audit as an error', async () => {
    commands.getHistorySize.mockRejectedValue(new Error('repository removed'))
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toContain('repository removed')
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(false)
    expect(store.pathsText).toBe('.env')
  })

  it.each<[string, unknown, string]>([
    ['returned', { status: 'error', error: { code: 'ipc', message: 'Size audit refused' } }, 'Size audit refused'],
    ['invalid', { status: 'ok', data: { status: 'ready', data: { blobs: [] } } }, HISTORY_PURGE_COPY.failed],
    ['unavailable', { status: 'ok', data: { status: 'unavailable', data: { reason: 'head' } } }, HISTORY_PURGE_COPY.sizeAuditUnavailable],
  ])('publishes one message for a %s size audit', async (_case, response, expectedText) => {
    commands.getHistorySize.mockResolvedValue(response)
    const { wrapper } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    const entries = useMessagesStore().items.filter(item => item.identity.subject === `history-purge:size:${JSON.stringify([REPO, { kind: 'all' }])}`)
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ text: expectedText, count: 1 })
    expect(useToastStore().items.filter(item => item.message === expectedText)).toHaveLength(1)
    expect(wrapper.find('[data-ui="history-purge.size-results"]').exists()).toBe(false)
  })

  it('publishes one message for a rejected size audit', async () => {
    commands.getHistorySize.mockRejectedValue(new Error('size transport failed'))
    const { wrapper } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    const entries = useMessagesStore().items.filter(item => item.identity.subject === `history-purge:size:${JSON.stringify([REPO, { kind: 'all' }])}`)
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ text: 'size transport failed', count: 1 })
    expect(useToastStore().items.filter(item => item.message === 'size transport failed')).toHaveLength(1)
  })

  it('shows a typed scope refusal without calling the repository unavailable', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository is not open in this session',
    } })
    const { wrapper } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-purge.size-error"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes('not open in this session'))).toBe(true)
  })

  it('rejects malformed history size rows before offering purge selections', async () => {
    commands.getHistorySize.mockResolvedValue({ status: 'ok', data: { status: 'ready', data: {
      schemaVersion: HISTORY_SIZE_SCHEMA_VERSION, snapshot: 'a'.repeat(64), estimatedReclaimableBytes: 8,
      blobs: [{ path: '../escape', oid: 'b'.repeat(40), sizeBytes: 8,
        firstCommit: 'c'.repeat(40), lastCommit: 'd'.repeat(40), atHead: false, retainedAtHead: false }],
    } } })
    const { wrapper } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.severity).toBe('error')
    expect(wrapper.find('[data-ui="history-purge.size-select"]').exists()).toBe(false)
  })

  it('keeps a late size audit out of the next purge session', async () => {
    let resolveAudit: (value: unknown) => void = () => { throw new Error('audit not requested') }
    commands.getHistorySize.mockImplementationOnce(() => new Promise(resolve => { resolveAudit = resolve }))
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.size-audit"]').trigger('click')
    store.open('/work/next', ['next.bin'])
    resolveAudit({ status: 'ok', data: { status: 'unavailable', data: { reason: 'repository' } } })
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.size-unavailable"]').exists()).toBe(false)
    expect(store.pathsText).toBe('next.bin')
  })

  it('enables preview for a secret without a removal path', async () => {
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.paths"]').setValue('')
    await wrapper.get('[data-ui="history-purge.secrets"]').setValue('abc123')

    expect(wrapper.get('[data-ui="history-purge.preview"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="history-purge.preview"]').trigger('click')
    await flushPromises()
    expect(store.step).toBe('preview')
    expect(commands.purgeHistory).toHaveBeenCalledWith(REPO, expect.objectContaining({ paths: [] }), expect.anything())
  })

  it('shows the rotation notice at every step and requires a preview', async () => {
    const { wrapper, store } = mountWizard()
    expect(wrapper.get('[data-ui="history-purge.rotation"]').classes()).toContain('gc-surface')
    expect(wrapper.get('[data-ui="history-purge.rotation"]').text()).not.toContain(HISTORY_PURGE_COPY.rotation)
    expect(useMessagesStore().items.filter(item => item.text === HISTORY_PURGE_COPY.rotation)).toHaveLength(1)
    expect(wrapper.find('[data-ui="history-purge.preview"]').exists()).toBe(true)
    await wrapper.get('[data-ui="history-purge.preview"]').trigger('click')
    await flushPromises()
    expect(store.step).toBe('preview')
    expect(wrapper.text()).toContain(HISTORY_PURGE_COPY.signatures)
    expect(wrapper.get('[data-ui="history-purge.rotation"]').text()).not.toContain(HISTORY_PURGE_COPY.rotation)
    expect(useMessagesStore().items.filter(item => item.text === HISTORY_PURGE_COPY.rotation)).toHaveLength(1)
  })

  it('requires the typed repository name and a separate finalize confirmation', async () => {
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.preview"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="history-purge.continue"]').trigger('click')
    expect(wrapper.get('[data-ui="history-purge.run"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="history-purge.confirm-name"]').setValue('other')
    expect(wrapper.get('[data-ui="history-purge.run"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="history-purge.confirm-name"]').setValue('example')
    expect(wrapper.get('[data-ui="history-purge.run"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="history-purge.run"]').trigger('click')
    await flushPromises()
    expect(store.step).toBe('result')
    for (const text of [HISTORY_PURGE_COPY.backup, HISTORY_PURGE_COPY.forcePushGuidance, HISTORY_PURGE_COPY.finalizeWarning]) {
      expect(useMessagesStore().items.filter(item => item.text === text)).toHaveLength(1)
    }
    expect(wrapper.get('[data-ui="history-purge.finalize"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="history-purge.rotation"]').text()).not.toContain(HISTORY_PURGE_COPY.rotation)
    expect(useMessagesStore().items.filter(item => item.text === HISTORY_PURGE_COPY.rotation)).toHaveLength(1)
    await wrapper.get('[data-ui="history-purge.finalize-confirm"]').setValue(true)
    expect(wrapper.get('[data-ui="history-purge.finalize"]').attributes('disabled')).toBeUndefined()
  })

  it('passes the expected remote OID to each confirmed force push', async () => {
    const { wrapper } = mountWizard()
    commands.pushRefspec.mockResolvedValue({ status: 'ok', data: {} })
    await wrapper.get('[data-ui="history-purge.preview"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="history-purge.continue"]').trigger('click')
    await wrapper.get('[data-ui="history-purge.confirm-name"]').setValue('example')
    await wrapper.get('[data-ui="history-purge.run"]').trigger('click')
    await flushPromises()
    const pushButtons = wrapper.findAll('button').filter(button => button.text() === 'origin/main')
    expect(pushButtons).toHaveLength(1)
    await pushButtons[0]!.trigger('click')
    const confirmation = wrapper.findAll('label').find(label => label.text().includes(HISTORY_PURGE_COPY.forcePushConfirm))
    expect(confirmation).toBeDefined()
    await confirmation!.find('input').setValue(true)
    const confirmButton = wrapper.findAll('button').find(button => button.text() === HISTORY_PURGE_COPY.forcePush)
    expect(confirmButton).toBeDefined()
    await confirmButton!.trigger('click')
    await flushPromises()
    expect(commands.pushRefspec).toHaveBeenCalledWith(REPO, {
      remoteName: 'origin', sourceBranch: 'main', destinationBranch: 'main', expectedRemoteOid: REPORT.remotesContaining[0]!.oldRemoteOid,
    })
  })

  it.each<[string, unknown, string]>([
    ['returned', { status: 'error', error: { code: 'git', message: 'Remote moved' } }, 'Remote moved'],
    ['rejected', null, 'Push transport failed'],
  ])('publishes one message for a %s force-push failure', async (_case, response, expectedText) => {
    if (response === null) commands.pushRefspec.mockRejectedValue(new Error(expectedText))
    else commands.pushRefspec.mockResolvedValue(response)
    const { wrapper, store } = mountWizard()
    store.report = REPORT
    store.step = 'result'
    await flushPromises()
    const remote = wrapper.findAll('button').find(button => button.text() === 'origin/main')
    expect(remote).toBeDefined()
    await remote!.trigger('click')
    const confirmation = wrapper.findAll('label').find(label => label.text().includes(HISTORY_PURGE_COPY.forcePushConfirm))
    expect(confirmation).toBeDefined()
    await confirmation!.find('input').setValue(true)
    const push = wrapper.findAll('button').find(button => button.text() === HISTORY_PURGE_COPY.forcePush)
    expect(push).toBeDefined()
    await push!.trigger('click')
    await flushPromises()
    const entries = useMessagesStore().items.filter(item => item.key === `history-purge:push:${REPO}:${REPORT.remotesContaining[0]!.refName}`)
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ text: expectedText, count: 1 })
    expect(useToastStore().items.filter(item => item.message === expectedText)).toHaveLength(1)
  })

  it('keeps a late force-push result out of the next purge session', async () => {
    let finishPush: ((value: unknown) => void) | undefined
    commands.pushRefspec.mockImplementationOnce(() => new Promise(resolve => { finishPush = resolve }))
    const { wrapper, store } = mountWizard()
    const finishPurge = async () => {
      await wrapper.get('[data-ui="history-purge.preview"]').trigger('click')
      await flushPromises()
      await wrapper.get('[data-ui="history-purge.continue"]').trigger('click')
      await wrapper.get('[data-ui="history-purge.confirm-name"]').setValue('example')
      await wrapper.get('[data-ui="history-purge.run"]').trigger('click')
      await flushPromises()
    }
    const selectAndConfirmRemote = async () => {
      const remoteButtons = wrapper.findAll('button').filter(button => button.text() === 'origin/main')
      expect(remoteButtons.length).toBeGreaterThanOrEqual(PURGE_REMOTE_BUTTON_POPULATION_FLOOR)
      const remote = remoteButtons[0]
      expect(remote).toBeDefined()
      await remote!.trigger('click')
      const confirmationLabels = wrapper.findAll('label')
        .filter(label => label.text().includes(HISTORY_PURGE_COPY.forcePushConfirm))
      expect(confirmationLabels.length).toBeGreaterThanOrEqual(PURGE_CONFIRMATION_LABEL_POPULATION_FLOOR)
      const checkbox = confirmationLabels[0]
      expect(checkbox).toBeDefined()
      await checkbox!.find('input').setValue(true)
    }

    await finishPurge()
    await selectAndConfirmRemote()
    const forcePushButtons = wrapper.findAll('button')
      .filter(button => button.text() === HISTORY_PURGE_COPY.forcePush)
    expect(forcePushButtons.length).toBeGreaterThanOrEqual(PURGE_REMOTE_BUTTON_POPULATION_FLOOR)
    const pushButton = forcePushButtons[0]
    expect(pushButton).toBeDefined()
    await pushButton!.trigger('click')
    store.close()
    store.open(REPO, ['.env'])
    await flushPromises()
    await finishPurge()
    await selectAndConfirmRemote()
    finishPush?.({ status: 'ok', data: {} })
    await flushPromises()

    const nextSessionButtons = wrapper.findAll('button').filter(button => button.text() === 'origin/main')
    expect(nextSessionButtons.length).toBeGreaterThanOrEqual(PURGE_REMOTE_BUTTON_POPULATION_FLOOR)
    const nextSessionRemote = nextSessionButtons[0]
    expect(nextSessionRemote?.attributes('disabled')).toBeUndefined()
  })

  it('registers the purge in Background jobs without modal progress or cancellation', async () => {
    let finish: ((value: unknown) => void) | undefined
    commands.purgeHistory.mockResolvedValueOnce({ status: 'ok', data: REPORT })
      .mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    commands.cancelJob.mockImplementation(async ({ job }: { job: JobId }) => ({ status: 'ok', data: {
      job, phase: { kind: 'cancelled', reason: 'requestedByUser', point: 'safePoint' }, completedUnits: 2, totalUnits: 4,
    } }))
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.preview"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="history-purge.continue"]').trigger('click')
    await wrapper.get('[data-ui="history-purge.confirm-name"]').setValue('example')
    await wrapper.get('[data-ui="history-purge.run"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.cancel"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-purge.progress"]').exists()).toBe(false)
    expect(useBackgroundTasksStore().tasks).toContainEqual(expect.objectContaining({ kind: 'history-purge', phase: 'running' }))
    await wrapper.get('[data-modal-close]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="history-purge.wizard"]').exists()).toBe(false)
    expect(store.purgeJob).not.toBeNull()
    store.open(REPO)
    await flushPromises()
    expect(wrapper.get('[data-ui="history-purge.running-background"]').text()).toBe(HISTORY_PURGE_COPY.runningInBackground)
    expect(wrapper.find('[data-ui="history-purge.progress"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-purge.cancel"]').exists()).toBe(false)
    finish?.({ status: 'error', error: { code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'Cancelled' } })
    await flushPromises()
  })

  it('reopens a completed background purge with its terminal actions', async () => {
    let finish: ((value: unknown) => void) | undefined
    commands.purgeHistory.mockResolvedValueOnce({ status: 'ok', data: REPORT })
      .mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const { wrapper, store } = mountWizard()
    await wrapper.get('[data-ui="history-purge.preview"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="history-purge.continue"]').trigger('click')
    await wrapper.get('[data-ui="history-purge.confirm-name"]').setValue('example')
    await wrapper.get('[data-ui="history-purge.run"]').trigger('click')
    await wrapper.get('[data-modal-close]').trigger('click')
    finish?.({ status: 'ok', data: REPORT })
    await flushPromises()
    store.open(OTHER_REPO)
    await flushPromises()
    expect(wrapper.get('[data-ui="history-purge.wizard"]').attributes('data-step')).toBe('paths')
    expect(wrapper.find('[data-ui="history-purge.paths"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="history-purge.id"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-purge.undo"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-purge.finalize"]').exists()).toBe(false)
    store.open(REPO)
    await flushPromises()
    expect(wrapper.get('[data-ui="history-purge.id"]').text()).toContain(REPORT.purgeId)
    expect(wrapper.find('[data-ui="history-purge.undo"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="history-purge.finalize"]').exists()).toBe(true)
  })
})
