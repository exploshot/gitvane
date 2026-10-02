import { beforeEach, vi } from 'vitest'

const counter = vi.hoisted(() => ({ value: 0 }))

vi.mock('@/utils/jobId', () => ({
  issueJobId: async (queryKey: string) => ({ queryKey, sequence: ++counter.value }),
}))

beforeEach(() => { counter.value = 0 })
