import { commands } from '@/types/generated/bindings'
import type { JobId } from '@/types/generated/bindings'

export async function issueJobId(queryKey: string): Promise<JobId> {
  const result = await commands.issueJobSequence()
  if (result.status === 'error') throw new Error(result.error.message)
  return { queryKey, sequence: result.data }
}
