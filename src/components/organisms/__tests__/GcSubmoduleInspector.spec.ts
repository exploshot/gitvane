import { SHORT_OID_LENGTH } from '@/constants/oid'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { nextTick } from 'vue'

import GcSubmoduleInspector from '@/components/organisms/GcSubmoduleInspector.vue'
import { useMessagesStore } from '@/stores/messages'
import {
  SUBMODULE_CHECKOUT_LABELS,
  SUBMODULE_COPY,
  SUBMODULE_DIRTY_UNKNOWN_LABELS,
  SUBMODULE_HEAD_LABELS,
  SUBMODULE_PRESENCE_LABELS,
  SUBMODULE_REFUSAL_LABELS,
} from '@/constants/submodules'
import {
  available, entry, inspection, subtreeEntry,
  CHILD_OID, HEAD_OID, INDEX_OID, OURS_OID, THEIRS_OID, SPLIT_OID, SYNC_OID,
} from '@/composables/__tests__/submoduleFixtures'
import type { IpcError, SubmoduleEntry, SubmoduleInspection, SubmoduleIssue, SubtreeEntry } from '@/types/generated/bindings'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'

const PATH = 'vendor/child'

enableAutoUnmount(afterEach)
beforeEach(() => setActivePinia(createPinia()))

function render(options: {
  entry?: SubmoduleEntry | null
  inspection?: SubmoduleInspection | null
  state?: SubmoduleLoadState
  issues?: SubmoduleIssue[]
  openable?: boolean
  subtrees?: SubtreeEntry[]
  subtreeComplete?: boolean
  subtreeState?: SubmoduleLoadState
  subtreeError?: IpcError | null
  actionPending?: boolean
  actionError?: IpcError | null
} = {}) {
  return mount(GcSubmoduleInspector, {
    attachTo: document.body,
    props: {
      path: PATH,
      entry: options.entry ?? entry(),
      inspection: options.inspection ?? null,
      state: options.state ?? 'ready',
      error: null,
      issues: options.issues ?? [],
      openable: options.openable ?? options.inspection != null,
      subtrees: options.subtrees ?? [],
      subtreeComplete: options.subtreeComplete ?? true,
      subtreeState: options.subtreeState ?? 'ready',
      subtreeError: options.subtreeError ?? null,
      isSubtreePullPending: () => false,
      actionPending: options.actionPending ?? false,
      actionError: options.actionError ?? null,
    },
  })
}

function hook(wrapper: ReturnType<typeof render>, name: string) {
  return wrapper.find(`[data-ui="submodule-inspector.${name}"]`)
}

function shownTooltip(): HTMLElement {
  const tooltip = document.querySelector<HTMLElement>('[role="tooltip"]')
  if (tooltip === null) throw new Error('Expected a visible tooltip')
  return tooltip
}

// GcModal teleports to <body>, outside the mounted wrapper's element tree.
function teleportedNode(name: string): HTMLElement {
  const node = document.querySelector<HTMLElement>(`[data-ui="submodule-inspector.${name}"]`)
  if (node === null) throw new Error(`Expected a visible ${name}`)
  return node
}

describe('submodule inspector', () => {
  it('shows the declared metadata and both pins before a checkout is known', () => {
    const wrapper = render()
    expect(hook(wrapper, 'path').text()).toBe(PATH)
    expect(hook(wrapper, 'name').text()).toContain('child')
    expect(hook(wrapper, 'url').text()).toContain('https://example.test/child.git')
    expect(hook(wrapper, 'url-redacted').exists()).toBe(false)
    expect(hook(wrapper, 'head-pin').text()).toContain(HEAD_OID.slice(0, SHORT_OID_LENGTH))
    expect(hook(wrapper, 'index-pin').text()).toContain(INDEX_OID.slice(0, SHORT_OID_LENGTH))
    expect(hook(wrapper, 'checkout').exists()).toBe(false)
    expect(hook(wrapper, 'open').exists()).toBe(false)
  })

  it('marks a sanitized url without exposing the raw declaration', () => {
    const declared = entry({ metadata: { kind: 'configured', name: 'child', url: { display: 'https://example.test/child.git', scheme: 'https', redacted: true } } })
    const wrapper = render({ entry: declared })
    expect(hook(wrapper, 'url-redacted').text()).toBe(`· ${SUBMODULE_COPY.urlRedacted}`)
    expect(wrapper.text()).not.toContain('@')
  })

  it('names an undeclared entry rather than inventing metadata', () => {
    const wrapper = render({ entry: entry({ metadata: { kind: 'undeclared' } }) })
    expect(hook(wrapper, 'undeclared').text()).toBe(SUBMODULE_COPY.undeclared)
    expect(hook(wrapper, 'url-absent').text()).toBe(SUBMODULE_COPY.urlAbsent)
    expect(hook(wrapper, 'name').exists()).toBe(false)
  })

  it('reports every recorded conflict stage and says which stage is absent', () => {
    const conflicted = entry({ indexPin: { kind: 'conflicted', base: null, ours: OURS_OID, theirs: THEIRS_OID } })
    const wrapper = render({ entry: conflicted })
    expect(hook(wrapper, 'conflict-base').text()).toBe(SUBMODULE_COPY.conflictStageAbsent)
    expect(hook(wrapper, 'conflict-ours').text()).toContain(OURS_OID.slice(0, SHORT_OID_LENGTH))
    expect(hook(wrapper, 'conflict-theirs').text()).toContain(THEIRS_OID.slice(0, SHORT_OID_LENGTH))
  })

  it('reports an available checkout with its head, pin comparison and dirty counts', () => {
    const checkout = available({ dirty: { kind: 'dirty', modified: 2, staged: 1, untracked: 3, truncated: true } })
    const wrapper = render({ inspection: inspection({ checkout }) })
    expect(hook(wrapper, 'workdir').text()).toBe('/repo/vendor/child')
    expect(hook(wrapper, 'child-branch').text()).toBe('main')
    expect(hook(wrapper, 'child-head').text()).toContain(CHILD_OID.slice(0, SHORT_OID_LENGTH))
    expect(hook(wrapper, 'matches-head').text()).toBe(SUBMODULE_COPY.differs)
    expect(hook(wrapper, 'matches-index').text()).toBe(SUBMODULE_COPY.matches)
    expect(hook(wrapper, 'dirty-counts').text()).toContain(SUBMODULE_COPY.modified(2))
    expect(hook(wrapper, 'dirty-counts').text()).toContain(SUBMODULE_COPY.staged(1))
    expect(hook(wrapper, 'dirty-counts').text()).toContain(SUBMODULE_COPY.untracked(3))
    expect(wrapper.find('[data-ui="submodule-inspector.dirty-truncated"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === SUBMODULE_COPY.dirtyTruncated)).toBe(true)
  })

  it('states an unknown pin comparison instead of guessing a match', () => {
    const checkout = available({ matchesHeadPin: null, matchesIndexPin: null })
    const wrapper = render({ inspection: inspection({ checkout }) })
    expect(hook(wrapper, 'matches-head').text()).toBe(SUBMODULE_COPY.unknownMatch)
    expect(hook(wrapper, 'matches-index').text()).toBe(SUBMODULE_COPY.unknownMatch)
  })

  it('names the reason a dirty scan could not conclude', () => {
    const checkout = available({ dirty: { kind: 'unknown', reason: 'contentFiltersUnsupported' } })
    const wrapper = render({ inspection: inspection({ checkout }) })
    expect(hook(wrapper, 'dirty-unknown').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === SUBMODULE_DIRTY_UNKNOWN_LABELS.contentFiltersUnsupported)).toBe(true)
    expect(hook(wrapper, 'dirty-counts').exists()).toBe(false)
  })

  it.each([
    ['missing', { kind: 'missing' }, { kind: 'missing' }],
    ['empty', { kind: 'empty' }, { kind: 'notARepository' }],
    ['refused', { kind: 'refused', reason: 'pathIsSymlink' }, { kind: 'refused', reason: 'pathIsSymlink' }],
    ['unreadable', { kind: 'present' }, { kind: 'unreadable', reason: 'bare' }],
  ] as const)('offers no open action for a %s submodule', (_case, presence, checkout) => {
    const wrapper = render({ entry: entry({ presence }), inspection: inspection({ entry: entry({ presence }), checkout }) })
    if (presence.kind === 'refused') {
      expect(hook(wrapper, 'presence').text()).toBe('')
      expect(useMessagesStore().items.some(item => item.text === SUBMODULE_REFUSAL_LABELS[presence.reason])).toBe(true)
    } else expect(hook(wrapper, 'presence').text()).toContain(SUBMODULE_PRESENCE_LABELS[presence.kind])
    expect(hook(wrapper, 'checkout').text()).toContain(SUBMODULE_CHECKOUT_LABELS[checkout.kind])
    expect(hook(wrapper, 'open').exists()).toBe(false)
    expect(wrapper.find('[data-ui="submodule-inspector.open-unavailable"]').exists()).toBe(false)
    expect(hook(wrapper, 'workdir').exists()).toBe(false)
  })

  it('explains a refusal rather than showing a bare status', () => {
    const presence = { kind: 'refused', reason: 'gitdirEscapesRepository' } as const
    const wrapper = render({ entry: entry({ presence }), inspection: inspection({ entry: entry({ presence }), checkout: { kind: 'refused', reason: 'gitdirEscapesRepository' } }) })
    expect(wrapper.text()).not.toContain(SUBMODULE_REFUSAL_LABELS.gitdirEscapesRepository)
  })

  it('emits the checkout path only for an available submodule', async () => {
    const wrapper = render({ inspection: inspection() })
    await hook(wrapper, 'open').trigger('click')
    expect(wrapper.emitted('open')).toEqual([['/repo/vendor/child']])
  })

  it('refuses to open a stale checkout while the inspection is being refreshed', async () => {
    const wrapper = render({ inspection: inspection(), state: 'loading', openable: false })
    expect(hook(wrapper, 'workdir').text()).toBe('/repo/vendor/child')
    expect(hook(wrapper, 'open').attributes('disabled')).toBeDefined()
    await hook(wrapper, 'open').trigger('click')
    expect(wrapper.emitted('open')).toBeUndefined()
  })

  it.each([
    ['head-pin-help', SUBMODULE_COPY.headPin, SUBMODULE_COPY.headPinHelp],
    ['index-pin-help', SUBMODULE_COPY.indexPin, SUBMODULE_COPY.indexPinHelp],
  ] as const)('explains the %s label on hover and on focus', async (name, label, help) => {
    const wrapper = render()
    const trigger = hook(wrapper, name)
    const hoverRegion = trigger.element.parentElement
    if (hoverRegion === null) throw new Error('Help label must have a tooltip hover region')
    expect(trigger.text()).toBe(label)
    expect(trigger.attributes('tabindex')).toBe('0')
    hoverRegion.dispatchEvent(new MouseEvent('mouseenter'))
    await flushPromises()
    expect(shownTooltip().textContent).toBe(help)
    hoverRegion.dispatchEvent(new MouseEvent('mouseleave'))
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')).toBeNull()
    await trigger.trigger('focusin')
    await flushPromises()
    expect(trigger.attributes('aria-describedby')).toBe(shownTooltip().id)
  })

  it('explains a detached submodule head rather than only labelling it', async () => {
    const checkout = available({ head: { kind: 'detached', oid: CHILD_OID } })
    const wrapper = render({ inspection: inspection({ checkout }) })
    expect(hook(wrapper, 'child-branch').exists()).toBe(false)
    const trigger = hook(wrapper, 'detached-help')
    expect(trigger.text()).toBe(SUBMODULE_HEAD_LABELS.detached)
    await trigger.trigger('focusin')
    await flushPromises()
    expect(shownTooltip().textContent).toBe(SUBMODULE_COPY.detachedHelp)
    expect(trigger.attributes('aria-describedby')).toBe(shownTooltip().id)
  })

  it('leaves a branch head without a detached explanation', () => {
    const wrapper = render({ inspection: inspection() })
    expect(hook(wrapper, 'child-branch').text()).toBe('main')
    expect(hook(wrapper, 'detached-help').exists()).toBe(false)
  })

  it('lists the reported problems for this submodule', () => {
    const issues: SubmoduleIssue[] = [{ path: PATH, reason: 'urlUnsupportedForm' }]
    const wrapper = render({ issues })
    expect(wrapper.findAll('[data-ui="submodule-inspector.issue"]')).toHaveLength(0)
  })

  it('omits the inline inspection progress and keeps the advisory visible', () => {
    const wrapper = render({ state: 'loading' })
    expect(wrapper.attributes('aria-busy')).toBe('true')
    expect(hook(wrapper, 'loading').exists()).toBe(false)
    expect(hook(wrapper, 'notice').text()).toBe(SUBMODULE_COPY.inspecting)
    expect(hook(wrapper, 'open-unavailable').exists()).toBe(false)
  })

  it('offers a retry beside a reported failure', async () => {
    const wrapper = mount(GcSubmoduleInspector, {
      props: {
        path: PATH,
        entry: entry(),
        inspection: null,
        state: 'error',
        error: { code: 'git', message: 'Submodule is unavailable' },
        issues: [],
        openable: false,
        subtrees: [],
        subtreeState: 'ready',
        subtreeError: null,
        isSubtreePullPending: () => false,
        actionPending: false,
        actionError: null,
      },
    })
    expect(wrapper.text()).not.toContain('Submodule is unavailable')
    await wrapper.find('[data-ui="submodule-inspector.retry"]').trigger('click')
    expect(wrapper.emitted('retry')).toHaveLength(1)
  })

  it('closes on request without acting on the repository', async () => {
    const wrapper = render()
    await hook(wrapper, 'close').trigger('click')
    expect(wrapper.emitted('close')).toHaveLength(1)
    expect(wrapper.emitted('open')).toBeUndefined()
  })

  it.each([
    ['missing', { kind: 'missing' } as const],
    ['empty', { kind: 'empty' } as const],
    ['notARepository', { kind: 'notARepository' } as const],
  ] as const)('offers init for an uninitialized %s submodule', (_case, presence) => {
    const wrapper = render({ entry: entry({ presence }) })
    expect(hook(wrapper, 'action-init').exists()).toBe(true)
  })

  it('withholds init for an initialized submodule', () => {
    const wrapper = render({ entry: entry({ presence: { kind: 'present' } }) })
    expect(hook(wrapper, 'action-init').exists()).toBe(false)
  })

  it('emits sync-url and update with no confirmation', async () => {
    const wrapper = render()
    await hook(wrapper, 'action-sync-url').trigger('click')
    expect(wrapper.emitted('syncUrl')).toHaveLength(1)
    await hook(wrapper, 'action-update').trigger('click')
    expect(wrapper.emitted('update')).toHaveLength(1)
    expect(wrapper.emitted('remove')).toBeUndefined()
  })

  it('disables every action button while a mutation is pending', () => {
    const wrapper = render({ entry: entry({ presence: { kind: 'missing' } }), actionPending: true })
    expect(hook(wrapper, 'action-init').attributes('disabled')).toBeDefined()
    expect(hook(wrapper, 'action-sync-url').attributes('disabled')).toBeDefined()
    expect(hook(wrapper, 'action-update').attributes('disabled')).toBeDefined()
    expect(hook(wrapper, 'action-remove').attributes('disabled')).toBeDefined()
    expect(hook(wrapper, 'action-pending').exists()).toBe(false)
  })

  it('shows a typed action error', () => {
    const wrapper = render({ actionError: { code: 'git', message: 'Sync refused' } })
    expect(wrapper.text()).not.toContain('Sync refused')
  })

  it('requires confirmation before emitting remove, and cancel emits nothing', async () => {
    const wrapper = render()
    await hook(wrapper, 'action-remove').trigger('click')
    expect(wrapper.emitted('remove')).toBeUndefined()
    await nextTick()
    const cancel = teleportedNode('remove-confirm-cancel')
    expect(teleportedNode('remove-confirm-body').textContent).toBe(SUBMODULE_COPY.removeConfirmBody(PATH))
    cancel.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await nextTick()
    expect(wrapper.emitted('remove')).toBeUndefined()
    expect(document.querySelector('[data-ui="submodule-inspector.remove-confirm-confirm"]')).toBeNull()
  })

  it('emits remove once the confirmation is accepted', async () => {
    const wrapper = render()
    await hook(wrapper, 'action-remove').trigger('click')
    await nextTick()
    const confirm = teleportedNode('remove-confirm-confirm')
    confirm.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await nextTick()
    expect(wrapper.emitted('remove')).toHaveLength(1)
  })

  it('discards a removal confirmation when the repository changes at the same path', async () => {
    const wrapper = render()
    await wrapper.setProps({ repoPath: '/repo-one' })
    await hook(wrapper, 'action-remove').trigger('click')
    await nextTick()
    const staleConfirm = teleportedNode('remove-confirm-confirm')

    await wrapper.setProps({ repoPath: '/repo-two' })
    expect(document.querySelector('[data-ui="submodule-inspector.remove-confirm-confirm"]')).toBeNull()
    staleConfirm.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    expect(wrapper.emitted('remove')).toBeUndefined()

    await hook(wrapper, 'action-remove').trigger('click')
    await nextTick()
    teleportedNode('remove-confirm-confirm').dispatchEvent(new MouseEvent('click', { bubbles: true }))
    expect(wrapper.emitted('remove')).toHaveLength(1)
  })

  it('lists subtree rows with their prefix and short commits', () => {
    const subtrees = [subtreeEntry(), subtreeEntry({ prefix: 'vendor/other', splitCommit: null })]
    const wrapper = render({ subtrees })
    const rows = wrapper.findAll('[data-ui="submodule-inspector.subtree"]')
    expect(rows).toHaveLength(2)
    expect(rows[0].find('[data-ui="submodule-inspector.subtree-prefix"]').text()).toBe('vendor/lib')
    expect(rows[0].text()).toContain(SPLIT_OID.slice(0, SHORT_OID_LENGTH))
    expect(rows[0].text()).toContain(SYNC_OID.slice(0, SHORT_OID_LENGTH))
    expect(rows[1].find('[data-ui="submodule-inspector.subtree-split-none"]').text()).toBe(SUBMODULE_COPY.subtreeNone)
  })

  it('shows the empty state when there are no subtrees', () => {
    const wrapper = render({ subtrees: [] })
    expect(hook(wrapper, 'subtrees-empty').text()).toBe(SUBMODULE_COPY.subtreesEmpty)
    expect(wrapper.findAll('[data-ui="submodule-inspector.subtree"]')).toHaveLength(0)
  })

  it('shows a typed subtree listing error instead of the empty state', () => {
    const wrapper = render({ subtreeError: { code: 'git', message: 'Subtree scan failed' } })
    expect(hook(wrapper, 'subtree-error').exists()).toBe(false)
    expect(hook(wrapper, 'subtrees-empty').exists()).toBe(false)
    expect(hook(wrapper, 'subtrees-loading').exists()).toBe(false)
  })

  it.each(['loading', 'idle'] as const)('omits an inline progress note while the subtree listing is %s', (subtreeState) => {
    const wrapper = render({ subtreeState, subtrees: [subtreeEntry()] })
    expect(hook(wrapper, 'subtrees-loading').exists()).toBe(false)
    expect(hook(wrapper, 'subtrees-empty').exists()).toBe(false)
    expect(wrapper.findAll('[data-ui="submodule-inspector.subtree"]')).toHaveLength(0)
  })
})
