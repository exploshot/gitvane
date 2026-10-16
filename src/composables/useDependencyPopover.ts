import { onScopeDispose, ref, shallowRef, useId, watch } from 'vue'
import type { Ref } from 'vue'
import type { DependencyIdentity, DependencyInsight } from '@/types/generated/bindings'
import { DEPENDENCY_DETAIL_COPY, DEPENDENCY_RELEASE_COPY, DEPENDENCY_STATUS_COPY, dependencyFailureReason } from '@/constants/dependencyInsights'
import type { DependencyTokenInteraction } from '@/constants/dependencyInsights'
import { DEPENDENCY_POPOVER } from '@/constants/dependencyPopover'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage } from '@/utils/ipcError'

import { isAnchorAvailable } from '@/composables/anchorVisibility'

export interface DependencyPopoverTarget {
  identity: DependencyIdentity
  version: string | null
  anchor: HTMLElement
  anchorText: string | null
  anchorRect: DOMRect
}
export type DependencyPopoverFailure = 'failed' | 'invalid' | null

function sameIdentity(left: DependencyIdentity, right: DependencyIdentity): boolean {
  return left.ecosystem === right.ecosystem && left.name === right.name && left.aliasOf === right.aliasOf
    && left.source === right.source && left.manifestPath === right.manifestPath && left.workspaceRoot === right.workspaceRoot
}

export function useDependencyPopover(context: Readonly<Ref<string>>, fetchInsight: (identity: DependencyIdentity, version: string | null) => Promise<DependencyInsight>) {
  const messages = useMessagesStore()
  const id = `dependency-popover-${useId()}`
  const target = shallowRef<DependencyPopoverTarget | null>(null)
  const insight = shallowRef<DependencyInsight | null>(null)
  const failure = ref<DependencyPopoverFailure>(null)
  const loading = ref(false)
  const visible = ref(false)
  const pinned = ref(false)
  const card = shallowRef<HTMLElement | null>(null)
  let generation = 0
  let openTimer: ReturnType<typeof setTimeout> | null = null
  let closeTimer: ReturnType<typeof setTimeout> | null = null
  let observer: MutationObserver | null = null
  let openPending: (() => void) | null = null
  function cancelClose(): void {
    if (closeTimer !== null) clearTimeout(closeTimer)
    closeTimer = null
  }
  function dismiss(): void {
    generation += 1
    if (openTimer !== null) clearTimeout(openTimer)
    openTimer = null
    openPending = null
    cancelClose()
    observer?.disconnect()
    observer = null
    visible.value = false
    loading.value = false
    pinned.value = false
    insight.value = null
    failure.value = null
    target.value = null
    document.removeEventListener('keydown', keydown)
    document.removeEventListener('scroll', scroll, true)
    document.removeEventListener('click', outsideClick, true)
  }
  function close(): void {
    const previous = target.value
    dismiss()
    if (previous !== null && isAnchorAvailable(previous.anchor) && previous.anchor.textContent === previous.anchorText) previous.anchor.focus()
  }
  function keydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') { event.preventDefault(); close() }
  }
  function outsideClick(event: MouseEvent): void {
    if (event.target instanceof Node && (card.value?.contains(event.target) || target.value?.anchor.contains(event.target))) return
    dismiss()
  }
  function scroll(event: Event): void {
    if (!pinned.value && (!(event.target instanceof Node) || !card.value?.contains(event.target))) dismiss()
  }
  function enter(identity: DependencyIdentity, anchor: HTMLElement, version: string | null): void {
    cancelClose()
    if (pinned.value) return
    if (target.value?.anchor === anchor && sameIdentity(target.value.identity, identity) && target.value.version === version) return
    dismiss()
    if (!isAnchorAvailable(anchor)) return
    const request: DependencyPopoverTarget = {
      identity: { ...identity }, version, anchor, anchorText: anchor.textContent, anchorRect: anchor.getBoundingClientRect(),
    }
    target.value = request
    const token = generation
    const owner = context.value
    const current = () => token === generation && context.value === owner && target.value === request
      && (pinned.value || (isAnchorAvailable(anchor) && anchor.textContent === request.anchorText))
    document.addEventListener('keydown', keydown)
    document.addEventListener('scroll', scroll, true)
    document.addEventListener('click', outsideClick, true)
    observer = new MutationObserver(() => {
      if (!pinned.value && (!isAnchorAvailable(anchor) || anchor.textContent !== request.anchorText)) dismiss()
    })
    observer.observe(document.body, {
      childList: true, characterData: true, subtree: true, attributes: true,
      attributeFilter: ['style', 'class', 'hidden', 'aria-hidden', 'inert', 'data-dependency-name'],
    })
    async function load(): Promise<void> {
      openTimer = null
      openPending = null
      if (!current()) { if (token === generation) dismiss(); return }
      visible.value = true
      loading.value = true
      try {
        const result = await fetchInsight({ ...request.identity }, request.version)
        if (!current()) return
        const subject = JSON.stringify([owner, request.identity, request.version])
        if (sameIdentity(result.identity, request.identity) && (result.resolved?.version ?? null) === request.version) {
          insight.value = result
          const detail = [result.unsupportedReason, dependencyFailureReason(result)].filter((value): value is string => value !== null).join('\n')
          const status = result.status === 'clear' && result.provenance.freshness !== 'fresh'
            ? result.provenance.freshness : result.status
          if (status !== 'clear' || detail !== '') messages.add({ key: `dependency-popover:${subject}`,
            identity: { kind: 'dependency-popover', subject }, severity: 'warning',
            source: DEPENDENCY_DETAIL_COPY.security, text: DEPENDENCY_STATUS_COPY[status], detail: detail || undefined })
          else messages.dismissKey(`dependency-popover:${subject}`)
          if (result.releases.state === 'offline' || result.releases.state === 'unsupported') messages.add({
            key: `dependency-popover:${subject}:releases`,
            identity: { kind: 'dependency-popover', subject: `${subject}:releases` }, severity: 'warning',
            source: DEPENDENCY_DETAIL_COPY.releases, text: DEPENDENCY_RELEASE_COPY[result.releases.state] })
          else messages.dismissKey(`dependency-popover:${subject}:releases`)
        } else {
          failure.value = 'invalid'
          messages.add({ key: `dependency-popover:${subject}`, identity: { kind: 'dependency-popover', subject },
            severity: 'error', source: DEPENDENCY_DETAIL_COPY.security, text: DEPENDENCY_DETAIL_COPY.identityMismatch })
        }
      } catch (reason) {
        if (current()) {
          failure.value = 'failed'
          const subject = JSON.stringify([owner, request.identity, request.version])
          messages.add({ key: `dependency-popover:${subject}`, identity: { kind: 'dependency-popover', subject },
            severity: 'error', source: DEPENDENCY_DETAIL_COPY.security,
            text: errorMessage(reason, DEPENDENCY_DETAIL_COPY.failed) })
        }
      } finally {
        if (current()) loading.value = false
      }
    }
    openPending = () => { void load() }
    openTimer = setTimeout(openPending, DEPENDENCY_POPOVER.delayMs)
  }
  function openNow(identity: DependencyIdentity, anchor: HTMLElement, version: string | null): void {
    enter(identity, anchor, version)
    if (openTimer !== null) clearTimeout(openTimer)
    openTimer = null
    openPending?.()
  }
  function pin(identity: DependencyIdentity, anchor: HTMLElement, version: string | null): void {
    if (pinned.value && target.value !== null
      && (target.value.anchor !== anchor || !sameIdentity(target.value.identity, identity) || target.value.version !== version)) dismiss()
    openNow(identity, anchor, version)
    if (target.value !== null) pinned.value = true
  }
  function leave(event: MouseEvent | FocusEvent): void {
    if (pinned.value) return
    const related = event.relatedTarget
    const focused = document.activeElement
    if (event instanceof MouseEvent && focused !== null && (target.value?.anchor.contains(focused) || card.value?.contains(focused))) return
    if (related instanceof Node && (target.value?.anchor.contains(related) || card.value?.contains(related))) return
    cancelClose()
    closeTimer = setTimeout(dismiss, DEPENDENCY_POPOVER.closeDelayMs)
  }
  function focusCard(event: KeyboardEvent): void {
    if (event.key === 'ArrowDown' && visible.value && card.value !== null) {
      event.preventDefault()
      event.stopPropagation()
      card.value.focus()
    }
  }
  function interact({ decoration, anchor, event }: DependencyTokenInteraction): void {
    if (event.type === 'click') pin(decoration.identity, anchor, decoration.version)
    else if (event.type === 'mouseenter' || event.type === 'focus') enter(decoration.identity, anchor, decoration.version)
    else if (event instanceof MouseEvent || event instanceof FocusEvent) leave(event)
    else if (event instanceof KeyboardEvent) {
      if (event.key === 'Enter' || event.key === ' ') {
        event.preventDefault()
        pin(decoration.identity, anchor, decoration.version)
      } else focusCard(event)
    }
  }
  watch(context, dismiss, { flush: 'sync' })
  onScopeDispose(dismiss)
  return { id, target, insight, failure, loading, visible, pinned, card, enter, leave, pin, interact, cardEnter: cancelClose, dismiss, close, focusCard }
}
