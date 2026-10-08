import { pluralize } from '@/utils/pluralize'

export const STACK_CONFLICT_AGENT_POLL_MS = 1000

export const STACK_CONFLICT_AGENT_COPY = {
  start: 'Ask an agent to propose a resolution',
  running: 'Conflict agent is working…',
  draft: 'Agent proposal',
  accept: 'Accept and apply proposal',
  reject: 'Reject proposal',
  failed: 'The conflict agent could not produce a proposal.',
  unavailable: 'The conflict agent is unavailable in QA.',
  applied: 'Agent proposal applied. Review the resolved files before continuing.',
  ours: 'Use current version',
  theirs: 'Use incoming version',
  merged: 'Use merged result',
  binary: (bytes: number) => pluralize(bytes, 'merged byte'),
} as const
