import { defineStore } from 'pinia'

import { commands } from '@/api/ipcCommands'
import { cancelSubmoduleJob, fetchSubmoduleInspection, fetchSubmodules, fetchSubtrees } from '@/composables/useRepository'
import { isSubmoduleInspection, isSubmoduleListing, isSubtreeListing, submoduleError, validateAddSubtreeInput, validateSubtreeRemoteUrl } from '@/composables/submoduleValidation'
import {
  SUBMODULE_COPY, SUBMODULE_DIRTY_UNKNOWN_LABELS, SUBMODULE_ISSUE_LABELS, SUBMODULE_MESSAGE_IDENTITY,
  SUBMODULE_OPEN_FAILURE_LABELS, SUBMODULE_REFUSAL_LABELS, SUBMODULE_TRUNCATION_LABELS,
} from '@/constants/submodules'
import { useMessagesStore } from '@/stores/messages'
import type { MessageInput } from '@/stores/messages'
import { isJobSuperseded, isNonFailureOperation, isTransientBusy, retryTransientRead } from '@/utils/ipcError'
import { issueJobId } from '@/utils/jobId'
import { isSuperseded } from '@/utils/superseded'
import type { IpcError, JobId, Result, SubmoduleInspection, SubmoduleListing, SubtreeListing } from '@/types/generated/bindings'

export const SUBMODULE_OPERATION = {
  list: 'list',
  inspection: 'inspection',
  subtreeList: 'subtree-list',
} as const

export const useSubmoduleOperationsStore = defineStore('submoduleOperations', () => {
  const messages = useMessagesStore()

  function warnOnce(input: MessageInput): void {
    if (messages.items.some(item => item.key === input.key && item.text === input.text)) return
    messages.add(input)
  }

  function reportFailure(repository: string | null, operation: string, error: IpcError): void {
    if (isNonFailureOperation(error) || isTransientBusy(error)) return
    messages.add({
      key: SUBMODULE_MESSAGE_IDENTITY.failureKey(repository, operation, error.code),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind,
        subject: SUBMODULE_MESSAGE_IDENTITY.failureSubject(repository, operation, error.code) },
      failure: { kind: SUBMODULE_MESSAGE_IDENTITY.kind, code: error.code, repository },
      severity: 'error', source: SUBMODULE_COPY.heading, text: error.message,
    })
  }

  function rejectActionWithoutRepository(path: string): IpcError {
    const error: IpcError = { code: 'validation', message: SUBMODULE_COPY.actionNoRepository }
    reportFailure(null, `action:${path}`, error)
    return error
  }

  async function allocateJob(key: string, repository: string, operation: string,
    current: () => boolean): Promise<JobId> {
    try {
      return await issueJobId(key)
    } catch (reason: unknown) {
      if (current() && !isJobSuperseded(reason)) reportFailure(repository, operation, submoduleError(reason))
      throw reason
    }
  }

  async function cancelJob(job: JobId, repository: string | null, operation: string,
    current: () => boolean): ReturnType<typeof cancelSubmoduleJob> {
    try {
      const result = await cancelSubmoduleJob(job)
      if (repository !== null && current() && result.status === 'error' && result.error.code !== 'job_not_found'
        && !isJobSuperseded(result.error)) reportFailure(repository, operation, result.error)
      return result
    } catch (reason: unknown) {
      if (repository !== null && current() && !isJobSuperseded(reason)) reportFailure(repository, operation, submoduleError(reason))
      throw reason
    }
  }

  async function runRead<T>(repository: string, operation: string, current: () => boolean,
    run: () => Promise<Result<T, IpcError>>, valid: (value: T) => boolean,
    accepted: (value: T) => void): Promise<Result<T, IpcError>> {
    try {
      const result = await retryTransientRead(run)
      if (!current() || isSuperseded(result)) return result
      if (result.status === 'error') {
        if (!isJobSuperseded(result.error)) reportFailure(repository, operation, result.error)
        return result
      }
      if (!valid(result.data)) {
        const error: IpcError = { code: 'ipc', message: SUBMODULE_COPY.invalid }
        reportFailure(repository, operation, error)
        return { status: 'error', error }
      }
      accepted(result.data)
      for (const message of messages.items) {
        if (message.key.startsWith(`submodule:${repository}:${operation}:`)) messages.dismiss(message.id)
      }
      return result
    } catch (reason: unknown) {
      if (current() && !isJobSuperseded(reason)) reportFailure(repository, operation, submoduleError(reason))
      throw reason
    }
  }

  function loadListing(repository: string, job: JobId, owner: object, current: () => boolean): Promise<Result<SubmoduleListing, IpcError>> {
    return runRead(repository, SUBMODULE_OPERATION.list, current, () => fetchSubmodules(repository, job, owner),
      isSubmoduleListing, listing => acceptListing(repository, listing))
  }

  function loadInspection(repository: string, path: string, job: JobId, owner: object,
    current: () => boolean): Promise<Result<SubmoduleInspection, IpcError>> {
    return runRead(repository, SUBMODULE_OPERATION.inspection, current, () => fetchSubmoduleInspection(repository, path, job, owner),
      value => isSubmoduleInspection(value) && value.entry.path === path,
      value => acceptInspection(repository, path, value))
  }

  function loadSubtrees(repository: string, job: JobId, owner: object,
    current: () => boolean): Promise<Result<SubtreeListing, IpcError>> {
    return runRead(repository, SUBMODULE_OPERATION.subtreeList, current, () => fetchSubtrees(repository, job, owner),
      isSubtreeListing, () => undefined)
  }

  async function mutate<T>(repository: string, path: string, current: () => boolean,
    run: () => Promise<Result<T, IpcError>>): Promise<Result<T, IpcError>> {
    try {
      const result = await run()
      if (current() && result.status === 'error' && !isJobSuperseded(result.error)) {
        reportFailure(repository, `action:${path}`, result.error)
      }
      return result
    } catch (reason: unknown) {
      if (current() && !isJobSuperseded(reason)) reportFailure(repository, `action:${path}`, submoduleError(reason))
      throw reason
    }
  }

  function initSubmodule(repository: string, path: string, current: () => boolean) {
    return mutate(repository, path, current, () => commands.initSubmodule(repository, path))
  }

  function syncSubmoduleUrl(repository: string, path: string, current: () => boolean) {
    return mutate(repository, path, current, () => commands.syncSubmoduleUrl(repository, path))
  }

  function updateSubmoduleToRecordedCommit(repository: string, path: string, current: () => boolean) {
    return mutate(repository, path, current, () => commands.updateSubmoduleToRecordedCommit(repository, path))
  }

  function removeSubmodule(repository: string, path: string, current: () => boolean) {
    return mutate(repository, path, current, () => commands.removeSubmodule(repository, path))
  }

  function addSubtree(repository: string, prefix: string, remoteUrl: string, gitRef: string,
    squash: boolean, current: () => boolean) {
    return mutate(repository, prefix, current, () => commands.addSubtree(repository, { prefix, remoteUrl, gitRef, squash }))
  }

  function pullSubtree(repository: string, prefix: string, remoteUrl: string, gitRef: string,
    squash: boolean, current: () => boolean) {
    return mutate(repository, prefix, current, () => commands.pullSubtree(repository, { prefix, remoteUrl, gitRef, squash }))
  }

  function acceptListing(repository: string, listing: SubmoduleListing): void {
    const activeWarnings = new Set<string>()
    for (const issue of listing.issues) activeWarnings.add(SUBMODULE_MESSAGE_IDENTITY.issueKey(repository, issue.path, issue.reason))
    for (const entry of listing.entries) if (entry.presence.kind === 'refused') {
      activeWarnings.add(SUBMODULE_MESSAGE_IDENTITY.presenceKey(repository, entry.path))
    }
    if (listing.truncation !== null) activeWarnings.add(SUBMODULE_MESSAGE_IDENTITY.truncationKey(repository))
    for (const issue of listing.issues) warnOnce({
      key: SUBMODULE_MESSAGE_IDENTITY.issueKey(repository, issue.path, issue.reason),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind,
        subject: SUBMODULE_MESSAGE_IDENTITY.issueSubject(repository, issue.path, issue.reason) },
      severity: 'warning', source: SUBMODULE_COPY.heading, text: SUBMODULE_ISSUE_LABELS[issue.reason],
      detail: issue.path ?? undefined,
    })
    for (const entry of listing.entries) if (entry.presence.kind === 'refused') warnOnce({
      key: SUBMODULE_MESSAGE_IDENTITY.presenceKey(repository, entry.path),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind,
        subject: SUBMODULE_MESSAGE_IDENTITY.presenceSubject(repository, entry.path) },
      severity: 'warning', source: SUBMODULE_COPY.heading, text: SUBMODULE_REFUSAL_LABELS[entry.presence.reason],
      detail: entry.path,
    })
    if (listing.truncation !== null) warnOnce({
      key: SUBMODULE_MESSAGE_IDENTITY.truncationKey(repository),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind,
        subject: SUBMODULE_MESSAGE_IDENTITY.truncationSubject(repository) },
      severity: 'warning', source: SUBMODULE_COPY.heading,
      text: SUBMODULE_TRUNCATION_LABELS[listing.truncation],
    })
    for (const message of messages.items) {
      if ((message.key.startsWith(`submodule-issue:${repository}:`)
        || message.key.startsWith(`submodule-presence:${repository}:`)
        || message.key === SUBMODULE_MESSAGE_IDENTITY.truncationKey(repository))
        && !activeWarnings.has(message.key)) messages.dismiss(message.id)
    }
  }

  function acceptInspection(repository: string, path: string, inspection: SubmoduleInspection): void {
    const checkout = inspection.checkout
    const reason = checkout.kind === 'refused' ? SUBMODULE_REFUSAL_LABELS[checkout.reason]
      : checkout.kind === 'unreadable' ? SUBMODULE_OPEN_FAILURE_LABELS[checkout.reason]
        : checkout.kind === 'available' && checkout.dirty.kind === 'unknown'
          ? SUBMODULE_DIRTY_UNKNOWN_LABELS[checkout.dirty.reason] : null
    const alreadyReported = checkout.kind === 'refused' && messages.items.some(item =>
      item.key === SUBMODULE_MESSAGE_IDENTITY.presenceKey(repository, path) && item.text === reason)
    if (reason !== null && !alreadyReported) warnOnce({
      key: SUBMODULE_MESSAGE_IDENTITY.checkoutKey(repository, path, reason),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind,
        subject: SUBMODULE_MESSAGE_IDENTITY.checkoutSubject(repository, path, reason) },
      severity: 'warning', source: SUBMODULE_COPY.heading, text: reason, detail: path,
    })
    if (checkout.kind === 'available' && checkout.dirty.kind === 'dirty' && checkout.dirty.truncated) warnOnce({
      key: SUBMODULE_MESSAGE_IDENTITY.dirtyTruncatedKey(repository, path),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind,
        subject: SUBMODULE_MESSAGE_IDENTITY.dirtyTruncatedSubject(repository, path) },
      severity: 'warning', source: SUBMODULE_COPY.inspector, text: SUBMODULE_COPY.dirtyTruncated,
    })
    const activeCheckoutKey = reason === null ? null : SUBMODULE_MESSAGE_IDENTITY.checkoutKey(repository, path, reason)
    for (const message of messages.items) {
      if (message.key.startsWith(`submodule-checkout:${repository}:${path}:`) && message.key !== activeCheckoutKey) {
        messages.dismiss(message.id)
      }
    }
  }

  function validateAdd(prefix: string, remoteUrl: string, namespace: string): boolean {
    const failure = validateAddSubtreeInput(prefix, remoteUrl)
    if (failure === null) return true
    messages.add({ key: SUBMODULE_MESSAGE_IDENTITY.addValidationKey(namespace),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind, subject: SUBMODULE_MESSAGE_IDENTITY.addValidationKey(namespace) },
      severity: 'error', source: SUBMODULE_COPY.addSubtreeHeading, text: failure })
    return false
  }

  function validatePull(remoteUrl: string, repository: string | null | undefined, prefix: string): boolean {
    const failure = validateSubtreeRemoteUrl(remoteUrl)
    if (failure === null) return true
    messages.add({ key: SUBMODULE_MESSAGE_IDENTITY.pullValidationKey(repository, prefix),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind,
        subject: SUBMODULE_MESSAGE_IDENTITY.pullValidationKey(repository, prefix) },
      severity: 'error', source: SUBMODULE_COPY.subtreesHeading, text: failure })
    return false
  }

  function requestRemoval(repository: string | null | undefined, path: string): void {
    messages.add({ key: SUBMODULE_MESSAGE_IDENTITY.removalKey(repository, path),
      identity: { kind: SUBMODULE_MESSAGE_IDENTITY.kind,
        subject: SUBMODULE_MESSAGE_IDENTITY.removalKey(repository, path) },
      severity: 'warning', source: SUBMODULE_COPY.inspector, text: SUBMODULE_COPY.removeConfirmWarning })
  }

  return { allocateJob, cancelJob, loadListing, loadInspection, loadSubtrees, rejectActionWithoutRepository,
    initSubmodule, syncSubmoduleUrl, updateSubmoduleToRecordedCommit, removeSubmodule,
    addSubtree, pullSubtree, validateAdd, validatePull, requestRemoval }
})
