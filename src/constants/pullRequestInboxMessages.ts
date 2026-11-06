import type { PrInboxBucket } from '@/types/generated/bindings'

export function prInboxAccountMessageKey(connectionId: string, bucket: PrInboxBucket | null): string {
  return JSON.stringify([connectionId, bucket])
}

export function prInboxAccountFailureMessageKey(connectionId: string, bucket: PrInboxBucket | null): string {
  return JSON.stringify([connectionId, bucket, 'failed'])
}

export function prInboxAccountRateLimitMessageKey(connectionId: string): string {
  return JSON.stringify([connectionId, 'rate-limited'])
}
