import { REVIEW_REPOSITORY_GRANT_RECOVERY_COPY } from '@/constants/reviewRepository'
import { useToastStore } from '@/stores/toasts'

export function reportReviewRepositoryGrantRecoveries(count: number): void {
  if (!(count > 0)) return
  useToastStore().show({
    key: REVIEW_REPOSITORY_GRANT_RECOVERY_COPY.toastKey,
    kind: 'warning',
    message: REVIEW_REPOSITORY_GRANT_RECOVERY_COPY.message(count),
  })
}
