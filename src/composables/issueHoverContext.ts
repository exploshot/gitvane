import type { InjectionKey, Ref } from 'vue'
import type { IssueHoverReference } from '@/composables/useIssueHovercard'
import type { IssueTrackerAssetOutcome } from '@/composables/useIssueTrackerAssets'
import type { RepositoryTrackerBinding } from '@/types/generated/bindings'
import type { IssueProviderContext } from '@/composables/issueReferences'
export interface IssueHoverContext {
  bindings: Readonly<Ref<RepositoryTrackerBinding[]>>
  provider: Readonly<Ref<IssueProviderContext | null>>
  id: string
  active: (reference: IssueHoverReference) => boolean
  enter: (reference: IssueHoverReference, anchor: HTMLElement, pointer?: boolean) => void
  register?: (owner: symbol, references: readonly IssueHoverReference[] | null, elements?: readonly HTMLElement[]) => void
  leave: (event: MouseEvent | FocusEvent) => void
  loadAsset?: (reference: IssueHoverReference, assetId: string) => Promise<IssueTrackerAssetOutcome>
  dismiss: () => void
  focusCard: (event: KeyboardEvent) => void
}
export const ISSUE_HOVER_CONTEXT: InjectionKey<IssueHoverContext> = Symbol('issue-hover-workspace')
