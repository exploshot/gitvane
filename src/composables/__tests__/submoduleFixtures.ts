import type {
  SubmoduleCheckout,
  SubmoduleEntry,
  SubmoduleInspection,
  SubmoduleListing,
  SubtreeEntry,
  SubtreeListing,
} from '@/types/generated/bindings'

export const HEAD_OID = '1111111111111111111111111111111111111111'
export const INDEX_OID = '2222222222222222222222222222222222222222'
export const CHILD_OID = '3333333333333333333333333333333333333333'
export const OURS_OID = '4444444444444444444444444444444444444444'
export const THEIRS_OID = '5555555555555555555555555555555555555555'
export const SPLIT_OID = '6666666666666666666666666666666666666666'
export const SYNC_OID = '7777777777777777777777777777777777777777'

export function entry(overrides: Partial<SubmoduleEntry> = {}): SubmoduleEntry {
  return {
    path: 'vendor/child',
    metadata: { kind: 'configured', name: 'child', url: { display: 'https://example.test/child.git', scheme: 'https', redacted: false } },
    headPin: { kind: 'pinned', oid: HEAD_OID },
    indexPin: { kind: 'staged', oid: INDEX_OID },
    presence: { kind: 'present' },
    ...overrides,
  }
}

export function available(overrides: Partial<Extract<SubmoduleCheckout, { kind: 'available' }>> = {}): SubmoduleCheckout {
  return {
    kind: 'available',
    workdirPath: '/repo/vendor/child',
    head: { kind: 'branch', name: 'main', oid: CHILD_OID },
    dirty: { kind: 'clean' },
    matchesHeadPin: false,
    matchesIndexPin: true,
    ...overrides,
  }
}

export function listing(overrides: Partial<SubmoduleListing> = {}): SubmoduleListing {
  return { entries: [entry()], truncation: null, issues: [], ...overrides }
}

export function inspection(overrides: Partial<SubmoduleInspection> = {}): SubmoduleInspection {
  return { entry: entry(), checkout: available(), ...overrides }
}

export function subtreeEntry(overrides: Partial<SubtreeEntry> = {}): SubtreeEntry {
  return {
    prefix: 'vendor/lib',
    splitCommit: SPLIT_OID,
    mainlineCommit: null,
    remoteHint: null,
    lastSyncCommit: SYNC_OID,
    ...overrides,
  }
}

export function subtreeListing(overrides: Partial<SubtreeListing> = {}): SubtreeListing {
  return { entries: [subtreeEntry()], complete: true, malformedCount: 0, ...overrides }
}
