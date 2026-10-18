import { reactive } from 'vue'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createPinia, setActivePinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { usePreviewStore } from '@/stores/preview'
import GcPreviewComparisonPanel from '@/components/organisms/GcPreviewComparisonPanel.vue'
import GcPreviewPanel from '@/components/organisms/GcPreviewPanel.vue'
import { PREVIEW_COPY } from '@/constants/preview'

type TestPreviewStore = Omit<ReturnType<typeof usePreviewStore>, 'records' | 'stop' | 'open'> & {
  records: Record<string, unknown>
  stop: ReturnType<typeof vi.fn>
  open: ReturnType<typeof vi.fn>
}
let store: TestPreviewStore
let actualOpen: ReturnType<typeof usePreviewStore>['open']
let actualStop: ReturnType<typeof usePreviewStore>['stop']
const api = vi.hoisted(() => ({ PreviewApiError: class extends Error {
  constructor(readonly ipcError: { code: string; message: string }) { super(ipcError.message) }
}, savePreviewProposal: vi.fn(), stopPreview: vi.fn(), authorizePreviewConfiguration: vi.fn(),
  revokePreviewAuthorization: vi.fn(), resolvePreviewIdentity: vi.fn(), readPreviewConfigurationSource: vi.fn() }))
const routes = vi.hoisted(() => ({ before: vi.fn(), after: vi.fn() }))
vi.mock('@/api/preview', () => api)
vi.mock('@/components/atoms/GcModal.vue', async () => {
  const { defineComponent, h } = await import('vue')
  return { default: defineComponent({
    props: { open: Boolean },
    setup(props, { slots }) { return () => props.open ? h('div', [slots.default?.(), slots.actions?.()]) : null },
  }) }
})
vi.mock('@/components/organisms/GcPreviewPanel.vue', async () => {
  const { defineComponent, h } = await import('vue')
  return { default: defineComponent({
    name: 'GcPreviewPanel',
    props: ['tabId', 'revision', 'sideLabel', 'comparisonStale', 'startAllowed', 'comparisonViewport', 'browserVisible', 'selectedSourceAbsent'],
    setup(props, { expose }) {
      expose({ openRoute: (path: string) => props.sideLabel === PREVIEW_COPY.before
        ? routes.before(path) : routes.after(path) })
      return () => h('div', { 'data-side': props.sideLabel }, [
        h('span', props.revision as string),
        h('button', { onClick: () => store.open(props.tabId as string) }, PREVIEW_COPY.retry),
      ])
    },
  }) }
})

const BASE = 'a'.repeat(40)
const HEAD = 'b'.repeat(40)
const NEXT_HEAD = 'c'.repeat(40)
const props = { tabId: 'review', repositoryPath: '/repository', pullRequestId: 'pull:1',
  baseRevision: BASE, headRevision: HEAD }
const baseId = `review:preview:before:${BASE}`
const headId = `review:preview:after:${HEAD}`

enableAutoUnmount(afterEach)
beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  const preview = usePreviewStore()
  actualOpen = preview.open.bind(preview)
  actualStop = preview.stop.bind(preview)
  store = preview as unknown as TestPreviewStore
  vi.spyOn(store, 'stop')
  vi.spyOn(store, 'open')
  store.records = reactive({})
  store.stop.mockResolvedValue(true)
  store.open.mockImplementation(async (id: string) => {
    const before = store.records[id] as Record<string, unknown>
    const after = store.records[headId] as { settings: unknown }
    store.records[id] = { ...before, settings: after.settings, status: { kind: 'configured', session: null }, error: null }
  })
  api.savePreviewProposal.mockResolvedValue(undefined)
  api.authorizePreviewConfiguration.mockResolvedValue(undefined)
  api.revokePreviewAuthorization.mockResolvedValue(undefined)
  routes.before.mockResolvedValue('notFoundByProbe')
  routes.after.mockResolvedValue('available')
})

describe('GcPreviewComparisonPanel', () => {
  it('keeps added and removed component absence on the correct revision', async () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props: { ...props,
      selectedPath: 'src/New.vue', baseSelectedPath: 'src/New.vue',
      baseSelectedSourceAbsent: true, headSelectedSourceAbsent: false } })
    let sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides.map(side => side.props('selectedSourceAbsent'))).toEqual([true, false])
    await wrapper.setProps({ baseSelectedSourceAbsent: false, headSelectedSourceAbsent: true })
    sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides.map(side => side.props('selectedSourceAbsent'))).toEqual([false, true])
    await wrapper.setProps({ headRevision: NEXT_HEAD })
    sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides.map(side => side.props('selectedSourceAbsent'))).toEqual([false, false])
  })

  it('offers Stop for a repository-lost preview with a known generation', async () => {
    store.records[baseId] = { liveGeneration: 2, status: { kind: 'unavailable', reason: 'repository' } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    const stop = wrapper.findAll('button').find(button => button.text() === PREVIEW_COPY.stopBefore)
    expect(stop).toBeDefined()
    await stop?.trigger('click')
    expect(store.stop).toHaveBeenCalledWith(baseId)
  })

  it.each([
    ['preview.show-before', baseId],
    ['preview.show-after', headId],
  ] as const)('keeps a failed side reachable from %s', async (selector, id) => {
    store.records[baseId] = { status: { kind: 'unavailable', reason: 'repository' } }
    store.records[headId] = { status: { kind: 'unavailable', reason: 'repository' } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get(`[data-ui="${selector}"]`).trigger('click')
    const side = wrapper.get(`[data-ui="preview.${id === baseId ? 'before' : 'after'}"]`)
    expect(side.text()).not.toContain(PREVIEW_COPY.unavailableReason('repository'))
    await side.get('button').trigger('click')
    expect(store.open).toHaveBeenCalledWith(id)
  })

  it('hides comparison guidance when either repository checkout is lost', async () => {
    const settings = { proposal: { requirements: [{ name: 'database', seedData: true }] }, localAuthorization: null }
    store.records[baseId] = reactive({ status: { kind: 'configured', session: null }, settings })
    store.records[headId] = reactive({ status: { kind: 'configured', session: null }, settings })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.find('.comparison-route').exists()).toBe(true)
    const before = store.records[baseId] as { status: { kind: string; reason?: string; session?: null } }
    before.status = { kind: 'unavailable', reason: 'repository' }
    await flushPromises()
    expect(wrapper.find('.comparison-route').exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.configuration-comparison"]').exists()).toBe(false)
    before.status = { kind: 'configured', session: null }
    await flushPromises()
    expect(wrapper.find('.comparison-route').exists()).toBe(true)
  })

  it('discards a configuration copy after repository loss and recovery', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:fixture', toolchain: 'fixture', requirements: [] }
    store.records[baseId] = reactive({ identity, settings: null, status: { kind: 'configured', session: null } })
    store.records[headId] = { settings: { proposal, localAuthorization: null }, status: { kind: 'configured', session: null } }
    let finishSave: (() => void) | undefined
    api.savePreviewProposal.mockReturnValueOnce(new Promise<void>(resolve => { finishSave = resolve }))
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    const before = store.records[baseId] as { status: { kind: string; reason?: string; session?: null } }
    before.status = { kind: 'unavailable', reason: 'repository' }
    await flushPromises()
    before.status = { kind: 'configured', session: null }
    await flushPromises()
    finishSave?.()
    await flushPromises()
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(store.open).not.toHaveBeenCalled()
  })

  it('uses one shared session when Before and After have the same OID', async () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props: { ...props, baseRevision: HEAD } })
    const sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides).toHaveLength(1)
    expect(sides[0]?.props('revision')).toBe(HEAD)
    expect(sides[0]?.props('tabId')).toBe(headId)
    expect(sides[0]?.props('sideLabel')).toBe(PREVIEW_COPY.identicalRevisions)
    expect(wrapper.get('[data-ui="preview.identical-revisions"]').text()).toBe(PREVIEW_COPY.sharedSession)
    expect(wrapper.find('[data-ui="preview.before"]').exists()).toBe(false)
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()
    expect(store.stop).not.toHaveBeenCalled()
    wrapper.unmount()
    expect(store.stop).not.toHaveBeenCalled()
  })

  it('keeps the exact before and after commits when the PR is force pushed', async () => {
    store.records[headId] = { status: { kind: 'configured', session: { phase: 'ready', identity: { revision: HEAD }, generation: 2 } } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.setProps({ headRevision: NEXT_HEAD })
    const sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides).toHaveLength(2)
    expect(sides[0]?.props('revision')).toBe(BASE)
    expect(sides[1]?.props('revision')).toBe(HEAD)
    expect(sides.every(side => side.props('comparisonStale') === true)).toBe(true)
    expect(store.records[headId]).toMatchObject({ status: { kind: 'configured', session: { identity: { revision: HEAD }, generation: 2 } } })
    expect(store.stop).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.stale-pair"]').exists()).toBe(false)
    const staleMessages = useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.stalePair)
    expect(staleMessages).toHaveLength(1)
    expect(staleMessages[0]?.identity).toEqual({ kind: 'preview',
      subject: JSON.stringify([props.tabId, 'stale-pair']) })
    await wrapper.get('[data-ui="preview.refresh-pair"]').trigger('click')
    await flushPromises()
    expect(store.stop).not.toHaveBeenCalledWith(baseId)
    expect(store.stop).toHaveBeenCalledWith(headId)
    expect(wrapper.findAllComponents(GcPreviewPanel)[1]?.props('revision')).toBe(NEXT_HEAD)
  })

  it('shows an unavailable base while the head stays independently available', () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props: { ...props, baseRevision: null } })
    expect(wrapper.get('[data-ui="preview.before"]').text()).toContain(PREVIEW_COPY.baseAbsent)
    expect(wrapper.get('[data-ui="preview.after"]').text()).toContain(HEAD)
    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(1)
  })

  it('keeps an absent base unmounted while the head repository is unavailable', () => {
    store.records[headId] = { identity: null, settings: null, status: { kind: 'unavailable', reason: 'repository' }, error: null }
    const wrapper = mount(GcPreviewComparisonPanel, { props: { ...props, baseRevision: null } })
    expect(wrapper.get('[data-ui="preview.before"]').text()).toContain(PREVIEW_COPY.baseAbsent)
    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(1)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('revision')).toBe(HEAD)
  })

  it('keeps both panels mounted while switching sides and shares the selected viewport', async () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props, attachTo: document.body })
    const sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides).toHaveLength(2)
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(true)
    sides[0]?.vm.$emit('viewportChange', 'mobile')
    await flushPromises()
    const matched = wrapper.findAllComponents(GcPreviewPanel)
    expect(matched).toHaveLength(2)
    expect(matched.map(side => side.props('comparisonViewport'))).toEqual(['mobile', 'mobile'])
    await wrapper.get('[data-ui="preview.show-after"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.show-after"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(false)
    expect(wrapper.get('[data-ui="preview.after"]').isVisible()).toBe(true)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.element).toBe(sides[0]?.element)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('browserVisible')).toBe(false)
    await wrapper.get('[data-ui="preview.show-before"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.show-before"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(true)
    expect(wrapper.get('[data-ui="preview.after"]').isVisible()).toBe(false)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.element).toBe(sides[0]?.element)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('browserVisible')).toBe(true)
    await wrapper.get('[data-ui="preview.show-both"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(true)
    expect(wrapper.get('[data-ui="preview.after"]').isVisible()).toBe(true)
    expect(wrapper.findAllComponents(GcPreviewPanel).map(side => side.element)).toEqual(sides.map(side => side.element))
    expect(store.stop).not.toHaveBeenCalled()
  })

  it('does not let one side failure or unequal readiness tear down the other', async () => {
    store.records[baseId] = { status: { kind: 'unavailable', reason: 'workspace' }, starting: false }
    store.records[headId] = { status: { kind: 'configured', session: { phase: 'ready' } }, starting: false }
    const wrapper = mount(GcPreviewComparisonPanel, { props, attachTo: document.body })
    const sides = wrapper.findAllComponents(GcPreviewPanel)
    expect(sides).toHaveLength(2)
    expect(store.stop).not.toHaveBeenCalled()
    expect(sides[0]?.props('startAllowed')).toBe(false)
    await wrapper.get('[data-ui="preview.show-after"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.show-after"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(false)
    await wrapper.get('[data-ui="preview.show-before"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.show-before"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('[data-ui="preview.before"]').isVisible()).toBe(true)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.element).toBe(sides[0]?.element)
    expect(store.stop).not.toHaveBeenCalled()
  })

  it('copies the authorized head configuration to the exact base on request', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:fixture', toolchain: 'fixture', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: null }
    store.records[headId] = { settings: { proposal, localAuthorization } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }], { branchName: null, worktreeIdentity: null }, null)
    expect(api.authorizePreviewConfiguration).toHaveBeenCalledWith(identity, localAuthorization)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(wrapper.get('[data-ui="preview.configuration-source"]').text()).toContain(HEAD)
  })

  it('drops a late configuration copy after the review pair changes', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:fixture', toolchain: 'fixture', requirements: [] }
    store.records[baseId] = { identity, settings: null }
    store.records[headId] = { settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } } }
    let finishSave: (() => void) | undefined
    api.savePreviewProposal.mockReturnValueOnce(new Promise<void>(resolve => { finishSave = resolve }))
    const wrapper = mount(GcPreviewComparisonPanel, { props })

    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    expect(finishSave).toBeDefined()
    await wrapper.setProps({ headRevision: NEXT_HEAD })
    finishSave?.()
    await flushPromises()
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    expect(store.open).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
  })

  it('confirms before replacing an outdated Before configuration and authorization', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const oldProposal = { image: 'sha256:old', toolchain: 'old', requirements: [] }
    const proposal = { image: 'sha256:new', toolchain: 'new', requirements: [] }
    const oldAuthorization = { proposalSha256: 'old', secretRefs: [], allowedRequirements: [] }
    const localAuthorization = { proposalSha256: 'new', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal: oldProposal, localAuthorization: oldAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text()).toBe(PREVIEW_COPY.configurationDifference)
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').text()).toBe(PREVIEW_COPY.confirmOverwrite)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="preview.cancel-overwrite"]').trigger('click')
    expect(wrapper.find('[data-ui="preview.confirm-overwrite"]').exists()).toBe(false)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }], { branchName: null, worktreeIdentity: null }, null)
    expect(api.authorizePreviewConfiguration).toHaveBeenCalledWith(identity, localAuthorization)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
  })

  it('revokes Before approval when copying an unauthorized After configuration', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text())
      .toBe(PREVIEW_COPY.configurationApprovalDifference)
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }], { branchName: null, worktreeIdentity: null }, null)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    expect(api.savePreviewProposal).toHaveBeenCalledTimes(1)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledTimes(1)
    expect(api.savePreviewProposal.mock.invocationCallOrder[0]!).toBeLessThan(
      api.revokePreviewAuthorization.mock.invocationCallOrder[0]!)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(wrapper.get('[data-ui="preview.configuration-source"]').text()).toContain(HEAD)
  })

  it('stops a running Before session before revoking its approval', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      status: { kind: 'configured', session: { phase: 'running' } }, starting: false }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockImplementationOnce(async (id: string) => {
      const before = store.records[id] as Record<string, unknown>
      store.records[id] = { ...before, status: { kind: 'configured', session: { phase: 'stopped' } } }
      return true
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledTimes(1)
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).toHaveBeenCalledTimes(1)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledTimes(1)
    expect(store.stop.mock.invocationCallOrder[0]!).toBeLessThan(
      api.savePreviewProposal.mock.invocationCallOrder[0]!)
    expect(store.stop.mock.invocationCallOrder[0]!).toBeLessThan(
      api.revokePreviewAuthorization.mock.invocationCallOrder[0]!)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(store.records[baseId]).toMatchObject({ status: { kind: 'configured', session: null } })
    expect(wrapper.get('[data-ui="preview.configuration-source"]').text()).toContain(HEAD)
  })

  it('waits for the opening Before session lookup before copying approval', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      status: { kind: 'configured', session: null }, sessionLookups: 1 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.find('[data-ui="preview.copy-configuration"]').exists()).toBe(false)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      status: { kind: 'configured', session: { phase: 'running', guestRunning: true } }, sessionLookups: 0 }
    store.stop.mockImplementationOnce(async (id: string) => {
      const before = store.records[id] as Record<string, unknown>
      store.records[id] = { ...before, status: { kind: 'configured', session: { phase: 'stopped', guestRunning: false } } }
      return true
    })
    await flushPromises()
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(store.stop.mock.invocationCallOrder[0]!).toBeLessThan(
      api.revokePreviewAuthorization.mock.invocationCallOrder[0]!)
  })

  it('holds an open copy confirmation during a later Before session lookup', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      status: { kind: 'configured', session: null }, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    const before = store.records[baseId] as Record<string, unknown>
    before.sessionLookups = 1
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    before.status = { kind: 'configured', session: { phase: 'running', guestRunning: true } }
    before.sessionLookups = 0
    store.stop.mockImplementationOnce(async (id: string) => {
      const current = store.records[id] as Record<string, unknown>
      store.records[id] = { ...current, status: { kind: 'configured', session: { phase: 'stopped', guestRunning: false } } }
      return true
    })
    await flushPromises()
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
  })

  it('keeps approval when a Before lookup starts during its stop', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      status: { kind: 'configured', session: { phase: 'running', guestRunning: true } }, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockImplementationOnce(async (id: string) => {
      const before = store.records[id] as Record<string, unknown>
      store.records[id] = { ...before, status: { kind: 'configured', session: { phase: 'stopped', guestRunning: false } }, sessionLookups: 1 }
      return true
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.copyConfigurationFailed)).toHaveLength(1)
  })

  it('keeps approval after a settled unavailable Before session lookup', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      status: { kind: 'configured', session: null }, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    const before = store.records[baseId] as Record<string, unknown>
    before.status = { kind: 'unavailable', reason: 'storage' }
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.copy-configuration"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).not.toHaveBeenCalled()
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    before.status = { kind: 'configured', session: null }
    before.error = PREVIEW_COPY.error
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.copy-configuration"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').attributes('disabled')).toBeDefined()
  })

  it('keeps approval when Before becomes unavailable while stopping its guest', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      status: { kind: 'configured', session: { phase: 'running', guestRunning: true } }, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockImplementationOnce(async (id: string) => {
      const before = store.records[id] as Record<string, unknown>
      store.records[id] = { ...before, status: { kind: 'unavailable', reason: 'storage' } }
      return true
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(useMessagesStore().items.at(-1)?.text).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('keeps approval when the Before lookup fails during proposal save', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization },
      status: { kind: 'configured', session: null }, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    api.savePreviewProposal.mockImplementationOnce(async () => {
      const before = store.records[baseId] as Record<string, unknown>
      before.status = { kind: 'unavailable', reason: 'storage' }
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledTimes(1)
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    expect(useMessagesStore().items.at(-1)?.text).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('keeps approval when a running Before session cannot be stopped', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } },
    status: { kind: 'configured', session: { phase: 'running' } }, starting: false }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockResolvedValueOnce(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(store.open).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('publishes only the repository failure when stopping Before loses the repository', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization: null },
      status: { kind: 'configured', session: { identity, generation: 1, phase: 'running', guestRunning: true } },
      liveGeneration: 1, stopping: false, sessionLookups: 0 }
    store.records[headId] = { settings: { proposal: { ...proposal, image: 'sha256:new' }, localAuthorization: null } }
    store.stop.mockImplementationOnce(actualStop)
    api.stopPreview.mockResolvedValueOnce({ kind: 'unavailable', value: 'repository' })
    mount(GcPreviewComparisonPanel, { props })
    const result = await store.copyComparisonConfiguration({ ...props, baseId, headId,
      baseRevision: BASE, current: () => true })
    expect(result).toBe('failed')
    expect(api.stopPreview).toHaveBeenCalledWith(identity, 1)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      text: PREVIEW_COPY.unavailableReason('repository'), severity: 'error', count: 1,
    })])
  })

  it.each([
    { phase: 'stopping', guestRunning: false },
    { phase: 'failed', guestRunning: true },
  ])('keeps approval while Before is $phase and cannot be stopped', async ({ phase, guestRunning }) => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } },
    status: { kind: 'configured', session: { phase, guestRunning } }, starting: false }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.stop.mockResolvedValueOnce(false)
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.revokePreviewAuthorization).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
  })

  it('blocks a new Before start while stopping it for a copy', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } },
    status: { kind: 'configured', session: { phase: 'running' } }, starting: false }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    let finishStop!: (stopped: boolean) => void
    store.stop.mockReturnValueOnce(new Promise<boolean>(resolve => { finishStop = resolve }))
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    expect(wrapper.findAllComponents(GcPreviewPanel)).toHaveLength(2)
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('startAllowed')).toBe(false)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    finishStop(false)
    await flushPromises()
    expect(wrapper.findAllComponents(GcPreviewPanel)[0]?.props('startAllowed')).toBe(true)
  })

  it('does not report a copy when Before becomes unavailable during reload', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="preview.configuration-source"]').text()).toContain(HEAD)
    const replacement = { image: 'sha256:replacement', toolchain: 'replacement', requirements: [] }
    store.records[headId] = { settings: { proposal: replacement, localAuthorization: null } }
    await flushPromises()
    store.open.mockImplementationOnce(async (id: string) => {
      store.records[id] = { identity: null, settings: null, status: { kind: 'unavailable', reason: 'repository' }, error: null }
    })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(store.records[baseId]).toMatchObject({ status: { kind: 'unavailable', reason: 'repository' }, settings: null })
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.configuration-error"]').exists()).toBe(false)
  })

  it('does not report a copy when Before reloads an outdated configuration', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const oldProposal = { image: 'sha256:old', toolchain: 'old', requirements: [] }
    const proposal = { image: 'sha256:new', toolchain: 'new', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal: oldProposal, localAuthorization: null } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.open.mockImplementationOnce(async (id: string) => {
      store.records[id] = { identity, settings: { proposal: oldProposal, localAuthorization: null },
        status: { kind: 'unavailable', reason: 'session' }, error: null }
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('publishes one message when the Before reload fails after identity resolution', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:new', toolchain: 'new', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal: { image: 'sha256:old', toolchain: 'old', requirements: [] },
      localAuthorization: null }, status: { kind: 'configured', session: null }, liveGeneration: null }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    api.resolvePreviewIdentity.mockResolvedValueOnce({ kind: 'identity', value: identity })
    api.readPreviewConfigurationSource.mockRejectedValueOnce(new Error('configuration unavailable'))
    store.open.mockImplementationOnce(actualOpen)
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
    expect(api.resolvePreviewIdentity).toHaveBeenCalledWith(props.repositoryPath, props.pullRequestId, BASE)
    expect(api.readPreviewConfigurationSource).toHaveBeenCalledWith(props.repositoryPath, identity)
    expect(store.records[baseId]).toMatchObject({ error: PREVIEW_COPY.error,
      status: { kind: 'unavailable', reason: 'configuration' } })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe(PREVIEW_COPY.error)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useBackgroundTasksStore().failures[0]?.message).toBe(PREVIEW_COPY.error)
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
  })

  it('does not report a copy when the reloaded Before session is unavailable', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    store.open.mockImplementationOnce(async (id: string) => {
      const after = store.records[headId] as { settings: unknown }
      store.records[id] = { identity, settings: after.settings,
        status: { kind: 'unavailable', reason: 'session' }, error: null }
    })
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(useMessagesStore().items.at(-1)?.text).toBe(PREVIEW_COPY.copyConfigurationFailed)
  })

  it('shows matching configuration with different local approval', () => {
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { settings: { proposal, localAuthorization: null } }
    store.records[headId] = { settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text())
      .toBe(PREVIEW_COPY.configurationApprovalDifference)
  })

  it('does not report a copy when revoking Before approval fails', async () => {
    const copyAction = vi.spyOn(store, 'copyComparisonConfiguration')
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    store.records[baseId] = { identity, settings: { proposal,
      localAuthorization: { proposalSha256: 'digest', secretRefs: [], allowedRequirements: [] } } }
    store.records[headId] = { settings: { proposal, localAuthorization: null } }
    api.revokePreviewAuthorization.mockRejectedValue(new Error('unavailable'))
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.revokePreviewAuthorization).toHaveBeenCalledWith(identity)
    expect(store.open).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="preview.configuration-source"]').exists()).toBe(false)
    expect(copyAction).toHaveBeenCalledOnce()
    const messages = useMessagesStore().items.filter(item => item.text === PREVIEW_COPY.copyConfigurationFailed)
    const failures = useBackgroundTasksStore().failures.filter(item => item.message === PREVIEW_COPY.copyConfigurationFailed)
    expect(messages.length).toBeGreaterThan(0)
    expect(failures.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(1)
    expect(failures).toHaveLength(1)
  })

  it('hides the copy action when both proposals match', () => {
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const localAuthorization = { proposalSha256: 'new', secretRefs: [], allowedRequirements: [] }
    store.records[baseId] = { identity: { revision: BASE },
      settings: { proposal, localAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text()).toBe(PREVIEW_COPY.configurationMatch)
    expect(wrapper.find('[data-ui="preview.copy-configuration"]').exists()).toBe(false)
  })

  it('confirms copying different authorization when proposals match', async () => {
    const identity = { repositoryIdentity: 'directory:1:2', providerRepositoryId: 'provider:1',
      pullRequestId: props.pullRequestId, revision: BASE }
    const proposal = { image: 'sha256:same', toolchain: 'same', requirements: [] }
    const oldAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: ['old'] }
    const localAuthorization = { proposalSha256: 'digest', secretRefs: [], allowedRequirements: ['new'] }
    store.records[baseId] = { identity, settings: { proposal, localAuthorization: oldAuthorization } }
    store.records[headId] = { settings: { proposal, localAuthorization } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    expect(wrapper.get('[data-ui="preview.configuration-comparison"]').text())
      .toBe(PREVIEW_COPY.configurationApprovalDifference)
    await wrapper.get('[data-ui="preview.copy-configuration"]').trigger('click')
    expect(wrapper.get('[data-ui="preview.confirm-overwrite"]').text()).toBe(PREVIEW_COPY.confirmOverwrite)
    expect(api.savePreviewProposal).not.toHaveBeenCalled()
    expect(api.authorizePreviewConfiguration).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="preview.confirm-overwrite"]').trigger('click')
    await flushPromises()
    expect(api.savePreviewProposal).toHaveBeenCalledWith(identity,
      [{ scope: { kind: 'repository' }, proposal }], { branchName: null, worktreeIdentity: null }, null)
    expect(api.authorizePreviewConfiguration).toHaveBeenCalledWith(identity, localAuthorization)
    expect(store.open).toHaveBeenCalledWith(baseId, props.repositoryPath, props.pullRequestId, BASE, true)
  })

  it('probes the same route independently and reports advisory not found and available sides', async () => {
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get(`input[aria-label="${PREVIEW_COPY.routeToSync}"]`).setValue('/new-component')
    const syncButton = wrapper.findAll('button').find(button => button.text() === PREVIEW_COPY.syncRoute)
    expect(syncButton).toBeDefined()
    await syncButton?.trigger('click')
    await flushPromises()
    expect(routes.before).toHaveBeenCalledWith('/new-component')
    expect(routes.after).toHaveBeenCalledWith('/new-component')
    await expect(routes.before.mock.results[0]?.value).resolves.toBe('notFoundByProbe')
    await expect(routes.after.mock.results[0]?.value).resolves.toBe('available')
  })

  it('stops both disposable sessions during teardown', async () => {
    store.records[baseId] = { status: { kind: 'configured', session: { phase: 'running', guestRunning: true } } }
    store.records[headId] = { status: { kind: 'configured', session: { phase: 'ready', guestRunning: true } } }
    const wrapper = mount(GcPreviewComparisonPanel, { props })
    await wrapper.get(`button[aria-label="${PREVIEW_COPY.close}"]`).trigger('click')
    await flushPromises()
    expect(store.stop).toHaveBeenCalledWith(baseId)
    expect(store.stop).toHaveBeenCalledWith(headId)
    expect(wrapper.emitted('close')).toHaveLength(1)
  })
})
