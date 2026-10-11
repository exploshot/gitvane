import { isRecord as record } from '@/composables/validation';
import { isIpcErrorCode } from '@/composables/useWorktrees';
import { SUBMODULE_COPY, SUBMODULE_CHECKOUT_LABELS, SUBMODULE_DIRTY_LABELS, SUBMODULE_DIRTY_UNKNOWN_LABELS, SUBMODULE_HEAD_LABELS, SUBMODULE_HEAD_PIN_LABELS, SUBMODULE_INDEX_PIN_LABELS, SUBMODULE_ISSUE_LABELS, SUBMODULE_MAX_BRANCH_LENGTH, SUBMODULE_MAX_ENTRIES, SUBMODULE_MAX_ISSUES, SUBMODULE_MAX_NAME_LENGTH, SUBMODULE_MAX_PATH_LENGTH, SUBMODULE_MAX_URL_LENGTH, SUBMODULE_OID_PATTERN, SUBMODULE_OPENABLE_CHECKOUT, SUBMODULE_OPEN_FAILURE_LABELS, SUBMODULE_PRESENCE_LABELS, SUBMODULE_REFUSAL_LABELS, SUBMODULE_TRUNCATION_LABELS, SUBMODULE_URL_SCHEME_LABELS, SUBTREE_MAX_ENTRIES, SUBTREE_MAX_PREFIX_LENGTH, SUBTREE_MAX_REMOTE_HINT_LENGTH } from '@/constants/submodules';
import type { IpcError, SubmoduleCheckout, SubmoduleDirty, SubmoduleEntry, SubmoduleHead, SubmoduleIndexPin, SubmoduleInspection, SubmoduleIssue, SubmoduleListing, SubmoduleMetadata, SubmodulePin, SubmodulePresence, SubmoduleTruncation, SubmoduleUrl, SubtreeEntry, SubtreeListing } from '@/types/generated/bindings';
export type SubmoduleLoadState = 'idle' | 'loading' | 'ready' | 'error'

export interface SubmoduleCheckoutDetail {
  workdirPath: string
  head: SubmoduleHead
  dirty: SubmoduleDirty
  matchesHeadPin: boolean | null
  matchesIndexPin: boolean | null
}

function bounded(value: unknown, limit: number): value is string {
  return typeof value === 'string' && value.length > 0 && value.length <= limit
}

function oid(value: unknown): value is string {
  return typeof value === 'string' && SUBMODULE_OID_PATTERN.test(value)
}

function nullableOid(value: unknown): value is string | null {
  return value === null || oid(value)
}

function labelled<T extends Record<string, string>>(labels: T, value: unknown): boolean {
  return typeof value === 'string' && Object.hasOwn(labels, value)
}

function isUrl(value: unknown): value is SubmoduleUrl {
  return record(value) && bounded(value.display, SUBMODULE_MAX_URL_LENGTH)
    && labelled(SUBMODULE_URL_SCHEME_LABELS, value.scheme) && typeof value.redacted === 'boolean'
}

function isMetadata(value: unknown): value is SubmoduleMetadata {
  if (!record(value)) return false
  if (value.kind === 'undeclared') return true
  return value.kind === 'configured' && bounded(value.name, SUBMODULE_MAX_NAME_LENGTH)
    && (value.url === null || isUrl(value.url))
}

function isHeadPin(value: unknown): value is SubmodulePin {
  if (!record(value) || !labelled(SUBMODULE_HEAD_PIN_LABELS, value.kind)) return false
  return value.kind !== 'pinned' || oid(value.oid)
}

function isIndexPin(value: unknown): value is SubmoduleIndexPin {
  if (!record(value) || !labelled(SUBMODULE_INDEX_PIN_LABELS, value.kind)) return false
  if (value.kind === 'staged') return oid(value.oid)
  if (value.kind === 'conflicted') return nullableOid(value.base) && nullableOid(value.ours) && nullableOid(value.theirs)
  return true
}

function isPresence(value: unknown): value is SubmodulePresence {
  if (!record(value) || !labelled(SUBMODULE_PRESENCE_LABELS, value.kind)) return false
  return value.kind !== 'refused' || labelled(SUBMODULE_REFUSAL_LABELS, value.reason)
}

function isEntry(value: unknown): value is SubmoduleEntry {
  return record(value) && bounded(value.path, SUBMODULE_MAX_PATH_LENGTH) && isMetadata(value.metadata)
    && isHeadPin(value.headPin) && isIndexPin(value.indexPin) && isPresence(value.presence)
}

function isIssue(value: unknown): value is SubmoduleIssue {
  return record(value) && labelled(SUBMODULE_ISSUE_LABELS, value.reason)
    && (value.path === null || bounded(value.path, SUBMODULE_MAX_PATH_LENGTH))
}

function isTruncation(value: unknown): value is SubmoduleTruncation | null {
  return value === null || labelled(SUBMODULE_TRUNCATION_LABELS, value)
}

export function isSubmoduleListing(value: unknown): value is SubmoduleListing {
  if (!record(value) || !Array.isArray(value.entries) || !Array.isArray(value.issues)) return false
  if (value.entries.length > SUBMODULE_MAX_ENTRIES || value.issues.length > SUBMODULE_MAX_ISSUES) return false
  if (!isTruncation(value.truncation) || !value.entries.every(isEntry) || !value.issues.every(isIssue)) return false
  return new Set(value.entries.map(entry => entry.path)).size === value.entries.length
}

function isChildHead(value: unknown): value is SubmoduleHead {
  if (!record(value) || !labelled(SUBMODULE_HEAD_LABELS, value.kind)) return false
  if (value.kind === 'detached') return oid(value.oid)
  return value.kind !== 'branch' || oid(value.oid) && bounded(value.name, SUBMODULE_MAX_BRANCH_LENGTH)
}

function isDirty(value: unknown): value is SubmoduleDirty {
  if (!record(value) || !labelled(SUBMODULE_DIRTY_LABELS, value.kind)) return false
  if (value.kind === 'unknown') return labelled(SUBMODULE_DIRTY_UNKNOWN_LABELS, value.reason)
  if (value.kind !== 'dirty') return true
  return [value.modified, value.staged, value.untracked].every(count => typeof count === 'number' && Number.isSafeInteger(count) && count >= 0)
    && typeof value.truncated === 'boolean'
}

function nullableFlag(value: unknown): value is boolean | null {
  return value === null || typeof value === 'boolean'
}

function isCheckout(value: unknown): value is SubmoduleCheckout {
  if (!record(value) || !labelled(SUBMODULE_CHECKOUT_LABELS, value.kind)) return false
  if (value.kind === 'refused') return labelled(SUBMODULE_REFUSAL_LABELS, value.reason)
  if (value.kind === 'unreadable') return labelled(SUBMODULE_OPEN_FAILURE_LABELS, value.reason)
  if (value.kind !== SUBMODULE_OPENABLE_CHECKOUT) return true
  return bounded(value.workdirPath, SUBMODULE_MAX_PATH_LENGTH) && isChildHead(value.head) && isDirty(value.dirty)
    && nullableFlag(value.matchesHeadPin) && nullableFlag(value.matchesIndexPin)
}

export function isSubmoduleInspection(value: unknown): value is SubmoduleInspection {
  return record(value) && isEntry(value.entry) && isCheckout(value.checkout)
}

function isSubtreeEntry(value: unknown): value is SubtreeEntry {
  return record(value) && bounded(value.prefix, SUBTREE_MAX_PREFIX_LENGTH)
    && nullableOid(value.splitCommit) && nullableOid(value.mainlineCommit) && oid(value.lastSyncCommit)
    && (value.remoteHint === null || bounded(value.remoteHint, SUBTREE_MAX_REMOTE_HINT_LENGTH))
}

export function isSubtreeListing(value: unknown): value is SubtreeListing {
  if (!record(value) || !Array.isArray(value.entries) || typeof value.complete !== 'boolean'
    || typeof value.malformedCount !== 'number' || !Number.isSafeInteger(value.malformedCount)
    || value.malformedCount < 0 || (value.malformedCount > 0 && value.complete)) return false
  if (value.entries.length > SUBTREE_MAX_ENTRIES) return false
  return value.entries.every(isSubtreeEntry)
}

export function isValidSubtreePrefix(prefix: string): boolean {
  if (prefix.length === 0 || prefix.startsWith('/')) return false
  return prefix.split('/').every(component => component !== '..')
}

export function validateSubtreeRemoteUrl(remoteUrl: string): string | null {
  return remoteUrl.length === 0 ? SUBMODULE_COPY.addSubtreeUrlRequired : null
}

export function validateAddSubtreeInput(prefix: string, remoteUrl: string): string | null {
  if (prefix.length === 0) return SUBMODULE_COPY.addSubtreePrefixRequired
  if (!isValidSubtreePrefix(prefix)) return SUBMODULE_COPY.addSubtreePrefixInvalid
  return validateSubtreeRemoteUrl(remoteUrl)
}

export function submoduleCheckoutDetail(checkout: SubmoduleCheckout): SubmoduleCheckoutDetail | null {
  if (checkout.kind !== SUBMODULE_OPENABLE_CHECKOUT) return null
  return {
    workdirPath: checkout.workdirPath,
    head: checkout.head,
    dirty: checkout.dirty,
    matchesHeadPin: checkout.matchesHeadPin,
    matchesIndexPin: checkout.matchesIndexPin,
  }
}

export function submoduleError(reason: unknown): IpcError {
  if (record(reason) && typeof reason.message === 'string' && reason.message.length > 0) {
    if (typeof reason.code === 'string' && isIpcErrorCode(reason.code)) {
      return { code: reason.code, message: reason.message }
    }
    return { code: 'ipc', message: reason.message }
  }
  return { code: 'ipc', message: SUBMODULE_COPY.failed }
}

