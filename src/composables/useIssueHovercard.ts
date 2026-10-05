import { onScopeDispose, ref, shallowRef, useId, watch } from 'vue'
import type { Ref } from 'vue'
import type { IssueReference } from '@/composables/issueReferences'
import type { ProviderIssue, TrackerIssueOutcome, TrackerIssuePreview } from '@/types/generated/bindings'
import { ISSUE_HOVER } from '@/constants/issueHover'

import { isAnchorAvailable } from '@/composables/anchorVisibility'

export type IssueHoverReference = Pick<IssueReference, 'connectionId' | 'issueId' | 'connectionIds'>
export interface IssueHoverTarget { reference: IssueHoverReference; anchor: HTMLElement }
export type IssueHoverOutcome = TrackerIssueOutcome | { kind: 'provider'; connectionId: string; issueId: string; issue: ProviderIssue }
  | { kind: 'providerLink'; connectionId: string; issueId: string }
  | { kind: 'sourcePicker'; connectionId: string; issueId: string; sources: { issue: TrackerIssuePreview; label: string }[] }

export function useIssueHovercard(context: Readonly<Ref<string>>, fetchIssue: (reference: IssueHoverReference) => Promise<IssueHoverOutcome>, onFailure?: (reference: IssueHoverReference) => void) {
  const id = `issue-hover-${useId()}`
  const target = shallowRef<IssueHoverTarget | null>(null)
  const outcome = shallowRef<IssueHoverOutcome | null>(null)
  const loading = ref(false)
  const visible = ref(false)
  const card = shallowRef<HTMLElement | null>(null)
  let generation = 0
  let openTimer: ReturnType<typeof setTimeout> | null = null
  let closeTimer: ReturnType<typeof setTimeout> | null = null
  let observer: MutationObserver | null = null
  function cancelClose(): void { if (closeTimer !== null) clearTimeout(closeTimer); closeTimer = null }
  function dismiss(): void {
    generation += 1
    if (openTimer !== null) clearTimeout(openTimer)
    openTimer = null
    cancelClose()
    observer?.disconnect(); observer = null
    visible.value = false; loading.value = false; outcome.value = null; target.value = null
    document.removeEventListener('keydown', keydown)
    document.removeEventListener('scroll', scroll, true)
  }
  function close(): void {
    const anchor = target.value?.anchor
    const focused = document.activeElement
    const restore = focused !== null && card.value?.contains(focused)
    dismiss()
    if (restore && anchor !== undefined && isAnchorAvailable(anchor)) anchor.focus()
  }
  function keydown(event: KeyboardEvent): void {
    if (event.key === 'Escape') close()
  }
  function scroll(event: Event): void {
    if (!(event.target instanceof Node) || !card.value?.contains(event.target)) dismiss()
  }
  function enter(reference: IssueHoverReference, anchor: HTMLElement): void {
    cancelClose()
    const nested = card.value?.contains(anchor) === true && target.value !== null
    const stableAnchor = nested && target.value !== null ? target.value.anchor : anchor
    if (target.value?.reference.connectionId === reference.connectionId && target.value.reference.issueId === reference.issueId
      && (target.value.anchor === anchor || nested)) return
    if (nested) {
      generation += 1
      if (openTimer !== null) clearTimeout(openTimer)
      openTimer = null
    } else dismiss()
    if (!isAnchorAvailable(stableAnchor)) return
    const request = { reference: { connectionId: reference.connectionId, issueId: reference.issueId,
      connectionIds: reference.connectionIds }, anchor: stableAnchor }
    target.value = request
    const token = generation
    const owner = context.value
    const anchorText = stableAnchor.textContent
    const current = () => token === generation && context.value === owner && target.value === request && isAnchorAvailable(stableAnchor) && stableAnchor.textContent === anchorText
    document.addEventListener('keydown', keydown)
    document.addEventListener('scroll', scroll, true)
    if (!nested) observer = new MutationObserver(records => {
      const relevant = records.some(record => record.type !== 'attributes'
        || (record.target instanceof Element && record.target.contains(stableAnchor)))
      if (relevant && (!isAnchorAvailable(stableAnchor) || stableAnchor.textContent !== anchorText)) dismiss()
    })
    if (!nested) observer?.observe(document.body, { childList: true, characterData: true, subtree: true,
      attributes: true, attributeFilter: ['style', 'class', 'hidden', 'aria-hidden', 'inert'] })
    openTimer = setTimeout(async () => {
      openTimer = null
      if (!current()) { if (token === generation) dismiss(); return }
      visible.value = true; if (!nested) loading.value = true
      try {
        const result = await fetchIssue(request.reference)
        if (!current()) return
        if (nested && card.value?.contains(document.activeElement)) card.value.focus()
        const identity = result.kind === 'found' ? result.issue : result
        outcome.value = (identity.connectionId === reference.connectionId || reference.connectionIds?.includes(identity.connectionId)) && identity.issueId === reference.issueId
          ? result : { kind: 'unavailable', ...request.reference, reason: 'invalidResponse' }
      } catch {
        if (current()) {
          if (nested && card.value?.contains(document.activeElement)) card.value.focus()
          onFailure?.(request.reference)
          outcome.value = { kind: 'unavailable', ...request.reference, reason: 'network' }
        }
      } finally { if (current()) loading.value = false }
    }, ISSUE_HOVER.delayMs)
  }
  function leave(event: MouseEvent | FocusEvent): void {
    const related = event.relatedTarget
    const focused = document.activeElement
    if (event instanceof MouseEvent && focused !== null && (target.value?.anchor.contains(focused) || card.value?.contains(focused))) return
    if (related instanceof Node && (target.value?.anchor.contains(related) || card.value?.contains(related))) return
    cancelClose()
    closeTimer = setTimeout(dismiss, ISSUE_HOVER.closeDelayMs)
  }
  function focusCard(event: KeyboardEvent): void {
    if (event.key === 'ArrowDown' && visible.value && card.value !== null) {
      event.preventDefault(); event.stopPropagation(); card.value.focus()
    }
  }
  watch(context, dismiss, { flush: 'sync' })
  onScopeDispose(dismiss)
  return { id, target, outcome, loading, visible, card, enter, leave, cardEnter: cancelClose, dismiss, close, focusCard }
}
