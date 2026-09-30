import { MILLISECONDS_PER_SECOND } from '@/constants/repositoryView'
import type { BranchRef, CommitNode, RefKind, Signature } from '@/types/generated/bindings'

export const FIXTURE_NOW_MS = 1_700_000_000_000
export const FIXTURE_NOW_SECONDS = Math.floor(FIXTURE_NOW_MS / MILLISECONDS_PER_SECOND)
export const HOUR_SECONDS = 3_600

export function makeSignature(name: string, secondsAgo: number): Signature {
  return {
    name,
    email: 'signature@example.com',
    timestamp: FIXTURE_NOW_SECONDS - secondsAgo,
    offsetMinutes: 0,
  }
}

export const parentSha = 'b'.repeat(40)
export const commitSha = 'a'.repeat(40)

export const authorSignature = makeSignature('Ada Lovelace', HOUR_SECONDS)

export const childCommit: CommitNode = {
  sha: commitSha,
  parents: [parentSha],
  author: authorSignature,
  committer: authorSignature,
  summary: 'Wire the repository view to the commit graph',
  body: 'A body paragraph explaining the change.',
}

export const rootCommit: CommitNode = {
  sha: parentSha,
  parents: [],
  author: makeSignature('Grace Hopper', HOUR_SECONDS * 2),
  committer: makeSignature('Grace Hopper', HOUR_SECONDS * 2),
  summary: 'Initial commit',
  body: null,
}

export function makeBranch(name: string, targetSha: string, kind: RefKind = 'localBranch'): BranchRef {
  return {
    name,
    fullName: `refs/${kind}/${name}`,
    kind,
    remoteName: kind === 'remoteBranch' ? name.slice(0, name.indexOf('/')) : null,
    targetSha,
    isHead: false,
    upstream: null,
    ahead: 0,
    behind: 0,
  }
}
