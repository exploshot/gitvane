import type { InjectionKey, Ref } from 'vue'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import type { RepositoryTrackerBinding } from '@/types/generated/bindings'
export interface IssueHoverContext {
  bindings: Readonly<Ref<RepositoryTrackerBinding[]>>
  id: string
  active: (reference: IssueHoverReference) => boolean
  enter: (reference: IssueHoverReference, anchor: HTMLElement) => void
  leave: (event: MouseEvent | FocusEvent) => void
  loadAsset?: (reference: IssueHoverReference, assetId: string) => Promise<Uint8Array | null>
  dismiss: () => void
  focusCard: (event: KeyboardEvent) => void
}
export const ISSUE_HOVER_CONTEXT: InjectionKey<IssueHoverContext> = Symbol('issue-hover-workspace')
