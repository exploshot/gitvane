import { commands } from '@/api/ipcCommands'
import type { JobId } from '@/types/generated/bindings'

const EPHEMERAL_JOB_SEQUENCE = 1

export function ephemeralJobId(prefix: string): JobId {
  return { queryKey: `${prefix}${crypto.randomUUID()}`, sequence: EPHEMERAL_JOB_SEQUENCE }
}

export async function issueJobId(queryKey: string): Promise<JobId> {
  const result = await commands.issueJobSequence()
  if (result.status === 'error') throw new Error(result.error.message)
  return { queryKey, sequence: result.data }
}
