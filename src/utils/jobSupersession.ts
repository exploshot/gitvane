import { shallowRef } from 'vue'
import type { JobId } from '@/types/generated/bindings'

export const supersededJob = shallowRef<JobId | null>(null)
