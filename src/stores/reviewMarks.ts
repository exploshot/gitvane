import { defineStore } from 'pinia'
import { clearReviewMark, listReviewMarks, setReviewMark } from '@/api/reviewMarks'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import type { ReviewAnalysis, ReviewAnalysisScope, ReviewMark, ReviewMarkSet, ReviewNodeId, ReviewStack, WorkspaceReview } from '@/types/generated/bindings'

import { errorMessage } from '@/utils/ipcError'
import { useMessagesStore } from '@/stores/messages'

export type ReviewMarkStatus = 'unreviewed' | 'reviewed' | 'changed' | 'new' | 'olderHead'

const EMPTY_MARKS: ReviewMarkSet = { current: [], olderHead: [] }

function nodeKey(node: ReviewNodeId): string {
  return node.kind === 'file'
    ? JSON.stringify([node.kind, node.fileId])
    : JSON.stringify([node.kind, node.fileId, node.sectionId])
}

function stableNodeKey(node: ReviewNodeId): string {
  return node.kind === 'section' ? JSON.stringify([node.kind, node.sectionId]) : nodeKey(node)
}

function scopeKey(scope: ReviewAnalysisScope): string {
  return JSON.stringify([scope.providerKind, scope.providerAccountId, scope.providerRepositoryId, scope.pullRequestId, scope.headOid])
}

function markFailureKey(scope: ReviewAnalysisScope, operation: string, node: ReviewNodeId | null): string {
  return JSON.stringify(['review-mark', scopeKey(scope), operation, node === null ? null : nodeKey(node)])
}

function publishMarkFailure(scope: ReviewAnalysisScope, operation: string, message: string, node: ReviewNodeId | null = null): void {
  useMessagesStore().add({ key: markFailureKey(scope, operation, node),
    severity: 'error', source: REVIEW_DETAIL_PANE_COPY.markFailed, text: message })
}

export const useReviewMarksStore = defineStore('reviewMarks', {
  state: () => ({
    scopeKey: null as string | null,
    review: null as WorkspaceReview | null,
    scope: null as ReviewAnalysisScope | null,
    marks: { ...EMPTY_MARKS } as ReviewMarkSet,
    sectionAnchors: {} as Record<string, string>,
    currentSectionsById: {} as Record<string, ReviewNodeId>,
    pending: false,
    error: null as string | null,
    generation: 0,
  }),
  getters: {
    currentNodeKeys(state): ReadonlySet<string> {
      return new Set(state.marks.current.map(mark => nodeKey(mark.nodeId)))
    },
    olderMarksByKey(state): ReadonlyMap<string, ReviewMark> {
      return new Map(state.marks.olderHead.map(mark => [stableNodeKey(mark.nodeId), mark]))
    },
    hasOlderSections(state): boolean {
      return state.marks.olderHead.some(mark => mark.nodeId.kind === 'section')
    },
  },
  actions: {
    async activate(review: WorkspaceReview, scope: ReviewAnalysisScope, analysis?: ReviewAnalysis): Promise<void> {
      this.sectionAnchors = {}
      this.currentSectionsById = {}
      if (analysis !== undefined) {
        for (const file of analysis.files) {
          for (const section of file.sectionTree?.sections ?? []) {
            const node: ReviewNodeId = { kind: 'section', fileId: file.id, sectionId: section.id }
            this.sectionAnchors[stableNodeKey(node)] = section.contentAnchor
            this.currentSectionsById[section.id] = node
          }
        }
      }
      const key = scopeKey(scope)
      if (this.scopeKey === key && this.review?.connectionId === review.connectionId) return
      const generation = ++this.generation
      this.scopeKey = key
      this.review = review
      this.scope = scope
      this.marks = { current: [], olderHead: [] }
      this.error = null
      this.pending = true
      try {
        const marks = await listReviewMarks(review, scope)
        if (this.generation === generation) {
          this.marks = marks
          useMessagesStore().dismissKey(markFailureKey(scope, 'activate', null))
        }
      } catch (reason: unknown) {
        if (this.generation === generation) {
          const message = errorMessage(reason, REVIEW_DETAIL_PANE_COPY.markFailed)
          this.error = message
          publishMarkFailure(scope, 'activate', message)
        }
      } finally {
        if (this.generation === generation) this.pending = false
      }
    },
    status(node: ReviewNodeId): ReviewMarkStatus {
      const key = nodeKey(node)
      if (this.currentNodeKeys.has(key)) return 'reviewed'
      const stableKey = stableNodeKey(node)
      const older = this.olderMarksByKey.get(stableKey)
      if (older !== undefined) {
        const currentAnchor = this.sectionAnchors[stableKey]
        if (older.contentAnchor !== null && currentAnchor !== undefined) {
          return older.contentAnchor === currentAnchor ? 'reviewed' : 'changed'
        }
        return 'olderHead'
      }
      if (node.kind === 'section' && this.sectionAnchors[stableKey] !== undefined && this.hasOlderSections) return 'new'
      return 'unreviewed'
    },
    currentSection(node: ReviewNodeId): ReviewNodeId | null {
      return node.kind === 'section' ? this.currentSectionsById[node.sectionId] ?? null : null
    },
    async toggle(node: ReviewNodeId): Promise<void> {
      const review = this.review
      const scope = this.scope
      if (review === null || scope === null || this.pending) return
      this.pending = true
      this.error = null
      const generation = this.generation
      const request = { review, scope, nodeId: node }
      try {
        const marks = this.status(node) === 'reviewed'
          ? await clearReviewMark(request)
          : await setReviewMark(request)
        if (this.generation === generation) {
          this.marks = marks
          useMessagesStore().dismissKey(markFailureKey(scope, 'toggle', node))
        }
      } catch (reason: unknown) {
        if (this.generation === generation) {
          const message = errorMessage(reason, REVIEW_DETAIL_PANE_COPY.markFailed)
          this.error = message
          publishMarkFailure(scope, 'toggle', message, node)
        }
      } finally {
        if (this.generation === generation) this.pending = false
      }
    },
    progress(stack: ReviewStack, analysis: ReviewAnalysis): { reviewed: number; total: number } {
      const fileIds = new Set(stack.fileIds)
      const nodes: ReviewNodeId[] = []
      for (const file of analysis.files) {
        if (!fileIds.has(file.id)) continue
        nodes.push({ kind: 'file', fileId: file.id })
        for (const section of file.sectionTree?.sections ?? []) {
          nodes.push({ kind: 'section', fileId: file.id, sectionId: section.id })
        }
      }
      return { reviewed: nodes.filter(node => this.status(node) === 'reviewed').length, total: nodes.length }
    },
  },
})
