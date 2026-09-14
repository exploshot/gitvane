import type { ReviewThreadComment } from '@/constants/reviewDrafts'
import type { ProviderReviewComment } from '@/types/generated/bindings'

export function toReviewThreadComment(comment: ProviderReviewComment): ReviewThreadComment {
  return {
    id: comment.id,
    author: comment.author,
    body: comment.body,
    createdAtSeconds: Math.floor(new Date(comment.createdAt).getTime() / 1000),
    resolved: comment.resolved ?? false,
    pending: false,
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
