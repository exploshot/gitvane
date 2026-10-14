import type { ReviewThreadComment } from '@/constants/reviewDrafts'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import type { ProviderReviewComment } from '@/types/generated/bindings'

function parseCreatedAtSeconds(createdAt: string): number | null {
  const milliseconds = new Date(createdAt).getTime()
  return Number.isFinite(milliseconds) ? Math.floor(milliseconds / MILLISECONDS_PER_SECOND) : null
}

export function toReviewThreadComment(comment: ProviderReviewComment): ReviewThreadComment {
  return {
    id: comment.id,
    author: comment.author,
    body: comment.body,
    createdAtSeconds: parseCreatedAtSeconds(comment.createdAt),
    resolved: comment.resolved ?? false,
  }
}

export function groupProviderComments(comments: readonly ProviderReviewComment[]): readonly { key: string; comments: readonly ProviderReviewComment[] }[] {
  const groups = new Map<string, ProviderReviewComment[]>()
  const order: string[] = []
  for (const comment of comments) {
    const key = comment.threadId ?? comment.id
    const existing = groups.get(key)
    if (existing === undefined) { groups.set(key, [comment]); order.push(key) }
    else existing.push(comment)
  }
  return order.map((key) => ({ key, comments: groups.get(key) ?? [] }))
}
