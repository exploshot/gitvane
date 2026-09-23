import { defineStore } from 'pinia'
import { markRaw } from 'vue'

import {
  LOCAL_PULL_REQUEST_COPY,
  LOCAL_PULL_REQUEST_ID_PREFIX,
  localPullRequestCreateRefusal,
  localPullRequestDiffRefusal,
  localPullRequestReadRefusal,
} from '@/constants/localPullRequests'
import { commands } from '@/types/generated/bindings'
import type {
  DiffFile,
  LocalPullRequestRecord,
  LocalPullRequestSource,
} from '@/types/generated/bindings'

export interface LocalPullRequestIdentity {
  repoPath: string
  localPullRequestId: string
}

export interface LocalPullRequestCreateInput {
  title: string
  baseRef: string
  headRef: string
}

export interface LocalReviewState {
  identity: LocalPullRequestIdentity
  record: LocalPullRequestRecord | null
  files: DiffFile[]
  loading: boolean
  error: string | null
  section: 'files' | 'comments' | 'checks'
  selectedPath: string | null
  generation: number
}

interface LocalPullRequestsState {
  repoPath: string | null
  records: LocalPullRequestRecord[]
  loading: boolean
  loaded: boolean
  creating: boolean
  error: string | null
  createError: string | null
  generation: number
  reviews: Record<string, LocalReviewState>
}

function message(reason: unknown): string {
  return reason instanceof Error ? reason.message : LOCAL_PULL_REQUEST_COPY.operationFailed
}

function branchSource(name: string): LocalPullRequestSource {
  return { kind: 'Branch', data: { name } }
}

function createId(): string {
  return `${LOCAL_PULL_REQUEST_ID_PREFIX}${crypto.randomUUID()}`
}

export const useLocalPullRequestsStore = defineStore('localPullRequests', {
  state: (): LocalPullRequestsState => ({
    repoPath: null,
    records: [],
    loading: false,
    loaded: false,
    creating: false,
    error: null,
    createError: null,
    generation: 0,
    reviews: {},
  }),
  actions: {
    async load(repoPath: string): Promise<boolean> {
      const generation = ++this.generation
      this.repoPath = repoPath
      this.loading = true
      this.loaded = false
      this.error = null
      try {
        const result = await commands.listLocalPullRequests({ repository_path: repoPath })
        if (generation !== this.generation || repoPath !== this.repoPath) return false
        if (result.status === 'error') {
          this.error = result.error.message
          return false
        }
        if (result.data.kind === 'Refused') {
          this.error = localPullRequestReadRefusal(result.data.data.reason)
          return false
        }
        this.records = markRaw(result.data.data.records)
        this.loaded = true
        return true
      } catch (reason: unknown) {
        if (generation === this.generation && repoPath === this.repoPath) this.error = message(reason)
        return false
      } finally {
        if (generation === this.generation && repoPath === this.repoPath) this.loading = false
      }
    },
    async create(repoPath: string, input: LocalPullRequestCreateInput): Promise<LocalPullRequestRecord | null> {
      if (this.creating) return null
      this.creating = true
      this.createError = null
      try {
        const result = await commands.createLocalPullRequest({
          repository_path: repoPath,
          id: createId(),
          title: input.title,
          base: branchSource(input.baseRef),
          head: branchSource(input.headRef),
        })
        if (result.status === 'error') {
          this.createError = result.error.message
          return null
        }
        if (result.data.kind === 'Refused') {
          this.createError = localPullRequestCreateRefusal(result.data.data.reason)
          return null
        }
        const record = markRaw(result.data.data.record)
        if (this.repoPath === repoPath) this.records = markRaw([record, ...this.records])
        return record
      } catch (reason: unknown) {
        this.createError = message(reason)
        return null
      } finally {
        this.creating = false
      }
    },
    registerReview(tabId: string, identity: LocalPullRequestIdentity): void {
      this.reviews[tabId] = {
        identity: { ...identity },
        record: null,
        files: [],
        loading: false,
        error: null,
        section: 'files',
        selectedPath: null,
        generation: 0,
      }
    },
    closeReview(tabId: string): void {
      delete this.reviews[tabId]
    },
    async loadReview(tabId: string): Promise<boolean> {
      const review = this.reviews[tabId]
      if (review === undefined || review.loading) return false
      const generation = ++review.generation
      review.loading = true
      review.error = null
      const request = {
        repository_path: review.identity.repoPath,
        id: review.identity.localPullRequestId,
      }
      try {
        const opened = await commands.openLocalPullRequest(request)
        if (this.reviews[tabId] !== review || review.generation !== generation) return false
        if (opened.status === 'error') {
          review.error = opened.error.message
          return false
        }
        if (opened.data.kind === 'Missing') {
          review.error = LOCAL_PULL_REQUEST_COPY.missing
          return false
        }
        if (opened.data.kind === 'Refused') {
          review.error = localPullRequestReadRefusal(opened.data.data.reason)
          return false
        }
        const record = opened.data.data.record
        const diff = await commands.readLocalPullRequestDiff({
          ...request,
          expected_revision_oid: record.revision_oid,
        })
        if (this.reviews[tabId] !== review || review.generation !== generation) return false
        if (diff.status === 'error') {
          review.error = diff.error.message
          return false
        }
        if (diff.data.kind === 'Refused') {
          review.error = localPullRequestDiffRefusal(diff.data.data.reason)
          return false
        }
        review.record = markRaw(diff.data.data.diff.record)
        review.files = markRaw(diff.data.data.diff.files)
        if (review.selectedPath !== null && !review.files.some((file) => file.newPath === review.selectedPath || file.oldPath === review.selectedPath)) {
          review.selectedPath = null
        }
        return true
      } catch (reason: unknown) {
        if (this.reviews[tabId] === review && review.generation === generation) review.error = message(reason)
        return false
      } finally {
        if (this.reviews[tabId] === review && review.generation === generation) review.loading = false
      }
    },
  },
})
