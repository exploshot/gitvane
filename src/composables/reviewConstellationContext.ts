import { inject } from 'vue'
import type { InjectionKey } from 'vue'
import type { useReviewConstellationController } from '@/composables/useReviewConstellationController'

export const reviewConstellationKey: InjectionKey<ReturnType<typeof useReviewConstellationController>> = Symbol('reviewConstellation')

export function useReviewConstellationContext() {
  const state = inject(reviewConstellationKey)
  if (state === undefined) throw new Error('Missing review constellation context')
  return state
}
