import type { StackMergeKind, StackOverrideRejectionReason, StackUnprojectedReason } from '@/types/generated/bindings'

export const STACK_MODE_COPY = {
  branch: 'Branch',
  step: '#',
  verdict: 'Verdict',
  parent: 'Parent',
  tip: 'Local tip',
  lease: 'Lease fence',
  remoteTip: 'Observed remote tip',
  base: 'PR base',
  projection: 'Provider projection',
  nativeChains: 'Native chains',
  baseChains: 'Base chains',
  unprojected: 'Edges the provider cannot express',
  rejectedOverrides: 'Rejected native chain overrides',
  reason: 'Reason',
  empty: '—',
  chainSeparator: ' → ',
  mergeKind: 'Merge kind',
  matched: 'Patch pairing',
  branchCommit: 'Branch commit',
  upstreamCommit: 'Upstream commit',
  unmatched: 'Unmatched commits',
  cancel: 'Cancel',
} as const

export const STACK_UNPROJECTED_LABELS = {
  secondaryParent: 'Secondary parent',
  fanOutSibling: 'Fan-out sibling',
  crossRepository: 'Cross-repository',
} satisfies Record<StackUnprojectedReason, string>

export const STACK_OVERRIDE_REJECTION_LABELS = {
  childIsJoin: 'Child is a join',
  childUnbound: 'Child has no provider binding',
  providerWithoutNativeStacks: 'Provider has no native stacks',
  changeRequestNotOpen: 'Pull request is not open',
  crossRepository: 'Cross-repository',
  forkNotNative: 'Fork is not native',
} satisfies Record<StackOverrideRejectionReason, string>

export const STACK_MERGE_KIND_LABELS = {
  mergeCommit: 'Merge commit',
  rebase: 'Rebase',
  squash: 'Squash',
} satisfies Record<StackMergeKind, string>
