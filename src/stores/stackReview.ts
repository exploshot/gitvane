import { defineStore } from 'pinia'
import { REVIEW_REPOSITORY_NOT_FOUND, REVIEW_REPOSITORY_NOT_IN_SESSION, REVIEW_REPOSITORY_PATH_UNAVAILABLE, REVIEW_REPOSITORY_UNAVAILABLE, reviewRepositoryUnavailableMessageKey } from '@/constants/reviewRepository'
import { isStackListingPayload, isStackNavigationView } from '@/composables/useStackPlan'
import { reportReviewRepositoryGrantRecoveries } from '@/composables/reportReviewRepositoryGrantRecoveries'
import { STACK_REVIEW_COPY as copy } from '@/constants/stackReview'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useWorkspaceStore } from '@/stores/workspace'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import { IpcApiError } from '@/api/ipcResult'
import type { IpcError, Stack, StackNavigationLink, StackNavigationView, StackNode, WorkspaceReview } from '@/types/generated/bindings'

import { errorMessage } from '@/utils/ipcError'

interface Association {
  generation: number
  busy: boolean
  repositoryUnavailable: boolean
  error: string | null
  repoPath: string | null
  choices: Stack[]
  stack: Stack | null
  navigation: StackNavigationView | null
}
function initial(generation: number): Association {
  return { generation, busy: true, repositoryUnavailable: false, error: null, repoPath: null, choices: [], stack: null, navigation: null }
}
type StackReviewOperation = 'discover' | 'associate' | 'navigate'

function stackReviewFailureKey(id: string, operation: StackReviewOperation, subject: string | null = null): string {
  return JSON.stringify(['stack-review', id, operation, subject])
}

function publishAssociationFailure(id: string, state: Association, error: IpcError,
  operation: StackReviewOperation, subject: string | null = null): void {
  state.repositoryUnavailable ||= error.code === REVIEW_REPOSITORY_NOT_FOUND
    || error.code === REVIEW_REPOSITORY_NOT_IN_SESSION || error.code === REVIEW_REPOSITORY_PATH_UNAVAILABLE
  state.error = state.repositoryUnavailable ? REVIEW_REPOSITORY_UNAVAILABLE : error.message
  const messages = useMessagesStore()
  const key = state.repositoryUnavailable ? reviewRepositoryUnavailableMessageKey(id) : stackReviewFailureKey(id, operation, subject)
  if (!state.repositoryUnavailable || !messages.items.some(item => item.key === key && item.text === state.error)) {
    messages.add({ key, severity: 'error', source: copy.title, text: state.error })
  }
}
function publishUnexpectedAssociationFailure(id: string, state: Association, reason: unknown,
  operation: StackReviewOperation, subject: string | null = null): void {
  if (reason instanceof IpcApiError) {
    publishAssociationFailure(id, state, reason.ipcError, operation, subject)
    return
  }
  if (!state.repositoryUnavailable) state.error = errorMessage(reason, copy.failed)
  if (state.error !== null) useMessagesStore().add({ key: stackReviewFailureKey(id, operation, subject),
    severity: 'error', source: copy.title, text: state.error })
}

function dismissAssociationFailure(id: string, operation: StackReviewOperation, subject: string | null = null): void {
  useMessagesStore().dismissKey(stackReviewFailureKey(id, operation, subject))
  useMessagesStore().dismissKey(reviewRepositoryUnavailableMessageKey(id))
}
function matches(node: StackNode, context: WorkspaceReview): boolean {
  const account = useProvidersStore().accounts.find(item => item.connectionId === context.connectionId)
  const binding = node.providerBinding
  return account !== undefined && binding !== null && binding.provider === account.kind
    && binding.accountId === account.accountId && binding.remoteRepositoryId === context.remoteId
}
function currentNode(stack: Stack, id: string): StackNode | null {
  const review = useReviewTabsStore().records[id]
  if (!review?.detail || review.detail.request.number !== review.context.number) return null
  const nodes = stack.nodes.filter(node => matches(node, review.context)
    && node.providerBinding?.changeRequestNumber === review.context.number
    && node.branchName === review.detail?.request.sourceBranch)
  return nodes.length === 1 ? nodes[0] : null
}
export function stackReviewParents(view: StackNavigationView): StackNavigationLink[] {
  const seen = new Set<string>()
  return [...view.parents, ...(view.join?.secondaryParents ?? [])].filter(link => {
    if (seen.has(link.branchName)) return false
    seen.add(link.branchName)
    return true
  })
}
export const useStackReviewStore = defineStore('stackReview', {
  state: () => ({ records: {} as Record<string, Association>, sequence: 0 }),
  actions: {
    async discover(id: string): Promise<void> {
      this.records[id] = initial(++this.sequence)
      const state = this.records[id]
      const review = useReviewTabsStore().records[id]
      const current = () => this.records[id]?.generation === state.generation
        && useReviewTabsStore().records[id] === review
      try {
        if (!review?.detail || !useReviewTabsStore().available(review)) throw new Error(copy.unavailable)
        const resolution = await commands.resolveReviewTabRepository(review.context.connectionId, review.context.remoteId)
        if (!current()) return
        if (resolution.status === 'error') {
          publishAssociationFailure(id, state, resolution.error, 'discover')
          return
        }
        reportReviewRepositoryGrantRecoveries(resolution.data.grantRecoveryCount)
        const listing = await commands.listStacksForRepository(resolution.data.repoPath)
        if (!current()) return
        if (listing.status === 'error') { publishAssociationFailure(id, state, listing.error, 'discover'); return }
        const payload: unknown = listing.data
        if (!isStackListingPayload(payload)) throw new Error(copy.invalid)
        state.repoPath = resolution.data.repoPath
        state.choices = payload.stacks.filter(stack => currentNode(stack, id) !== null)
        dismissAssociationFailure(id, 'discover')
      } catch (error) { if (current()) publishUnexpectedAssociationFailure(id, state, error, 'discover') }
      finally { if (current()) state.busy = false }
    },
    async associate(id: string, stackId: string): Promise<void> {
      const state = this.records[id]
      const stack = state?.choices.find(item => item.id === stackId)
      if (!state) return
      const node = stack === undefined ? null : currentNode(stack, id)
      if (!stack || !node || state.repoPath === null) {
        if (!state.repositoryUnavailable) publishUnexpectedAssociationFailure(id, state, new Error(copy.invalid), 'associate', stackId)
        return
      }
      const generation = ++this.sequence
      state.generation = generation
      state.busy = true
      state.error = state.repositoryUnavailable ? REVIEW_REPOSITORY_UNAVAILABLE : null
      state.navigation = null
      state.stack = null
      try {
        const result = await commands.getStackNavigationView(state.repoPath, stack, node.branchName)
        if (this.records[id]?.generation !== generation) return
        if (result.status === 'error') { publishAssociationFailure(id, state, result.error, 'associate', stackId); return }
        if (!isStackNavigationView(result.data) || result.data.stackId !== stack.id
          || result.data.branchName !== node.branchName
          || !Number.isInteger(result.data.position.index) || !Number.isInteger(result.data.position.count)
          || result.data.position.index < 1 || result.data.position.index > result.data.position.count
          || currentNode(stack, id) === null) throw new Error(copy.invalid)
        state.stack = stack
        state.navigation = result.data
        if (result.data.join?.gateOpen === false) useBackgroundTasksStore().warn({ kind: 'component-progress',
          subject: copy.title, identityKey: id }, copy.gateClosed)
        else useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: null,
          subject: copy.title, identityKey: id })
        state.repositoryUnavailable = false
        state.error = null
        dismissAssociationFailure(id, 'associate', stackId)
      } catch (error) { if (this.records[id]?.generation === generation) publishUnexpectedAssociationFailure(id, state, error, 'associate', stackId) }
      finally { if (this.records[id]?.generation === generation) state.busy = false }
    },
    target(id: string, branch: string): StackNode | null {
      const state = this.records[id]
      const review = useReviewTabsStore().records[id]
      if (!state?.stack || !state.navigation || !review || currentNode(state.stack, id) === null) return null
      const link = [...stackReviewParents(state.navigation), ...state.navigation.children].find(item => item.branchName === branch)
      const nodes = state.stack.nodes.filter(node => node.branchName === branch && matches(node, review.context)
        && node.providerBinding?.changeRequestNumber === link?.changeRequestNumber)
      return link && nodes.length === 1 ? nodes[0] : null
    },
    async navigate(id: string, branch: string): Promise<void> {
      const state = this.records[id]
      const review = useReviewTabsStore().records[id]
      if (!state || !review) return
      const node = this.target(id, branch)
      if (state.busy || review.busy || review.submitting) return
      if (!node?.providerBinding || !state.stack || state.repoPath === null) {
        if (!state.repositoryUnavailable) publishUnexpectedAssociationFailure(id, state, new Error(copy.invalid), 'navigate', branch)
        return
      }
      const target = useWorkspaceStore().openReviewTab(
        { ...review.context, number: node.providerBinding.changeRequestNumber },
        `#${node.providerBinding.changeRequestNumber} ${node.branchName}`,
      )
      const reviews = useReviewTabsStore()
      const sourceGeneration = state.generation
      const targetAssociation = this.records[target]
      const targetAssociationGeneration = targetAssociation?.generation
      const targetReview = reviews.records[target]
      const loading = reviews.load(target)
      const loadGeneration = targetReview.generation
      const loaded = await loading
      if (this.records[id] !== state || state.generation !== sourceGeneration
        || this.records[target] !== targetAssociation
        || this.records[target]?.generation !== targetAssociationGeneration
        || reviews.records[target] !== targetReview || targetReview.generation !== loadGeneration
        || !loaded || targetReview.busy || targetReview.submitting || targetReview.error !== null || !targetReview.detail
        || !reviews.available(targetReview)) return
      this.records[target] = { ...initial(++this.sequence), busy: false, repoPath: state.repoPath, choices: [state.stack] }
      await this.associate(target, state.stack.id)
    },
  },
})
