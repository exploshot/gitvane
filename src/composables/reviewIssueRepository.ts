import type { ComputedRef, InjectionKey, Ref } from 'vue'

export interface ReviewIssueRepositoryOption {
  id: string
  label: string
  repoPath: string | null
}

export interface ReviewIssueRepositoryContext {
  reviewing: ComputedRef<boolean>
  repositoryTabs: ComputedRef<readonly ReviewIssueRepositoryOption[]>
  reviewRepository: Ref<string | null>
}

export const REVIEW_ISSUE_REPOSITORY_CONTEXT: InjectionKey<ReviewIssueRepositoryContext> = Symbol('review-issue-repository')
