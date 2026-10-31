import { defineStore } from 'pinia'

import type { ProviderMapping } from '@/composables/providerRepositoryMappingCache'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import type { NotLinkedReason } from '@/constants/repositoryPullRequestsPanel'
import { PROVIDER_STALE_REMOTE_TASK_IDENTITY, REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import { REMOTE_SESSION_ERROR_CODES, REMOTE_SESSION_UNAVAILABLE_ERROR_CODE, REPOSITORY_SESSION_ERROR_CODE, REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/copy'
import { REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT, REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER, SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import type { StaleRemoteUrl } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode, isNonFailureOperation } from '@/utils/ipcError'
import { isCredentialPending, isTransientBusy } from '@/utils/transientErrors'

const REPOSITORY_PROVIDER_LINK_MESSAGE_PREFIX = 'repository-provider-link'
const PANEL_REPOSITORY_MESSAGE_PREFIX = 'pull-request-panel-repository'
const PROVIDER_REVALIDATION_MESSAGE_PREFIX = 'provider-revalidation'

export type PanelRepositoryState =
  | { kind: 'ready'; identity: string }
  | { kind: 'loading' }
  | { kind: 'authorization'; message: string }
  | { kind: 'unavailable'; scope: 'repository' | 'remoteSession'; message: string }

function linkMessageKey(repoPath: string): string {
  return `${REPOSITORY_PROVIDER_LINK_MESSAGE_PREFIX}:${repoPath}`
}

function recordNotLinked(repoPath: string, reason: NotLinkedReason): void {
  useBackgroundTasksStore().warn({ kind: 'component-progress', repoPath,
    subject: REPOSITORY_PULL_REQUESTS_PANEL_COPY.notLinkedHeading, identityKey: reason },
  REPOSITORY_PULL_REQUESTS_PANEL_COPY.notLinkedReason[reason])
}

function recordStaleRemoteUrl(repoPath: string, stale: StaleRemoteUrl): void {
  useBackgroundTasksStore().warn({ kind: 'component-progress', repoPath,
    subject: REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading, identityKey: PROVIDER_STALE_REMOTE_TASK_IDENTITY },
  REPOSITORY_PULL_REQUESTS_PANEL_COPY.staleRemoteUrl(stale.remoteFullPath, stale.currentFullPath))
}

function publishCredentialUnavailable(): void {
  useMessagesStore().add({ key: 'credential-store:provider',
    failure: { kind: 'repository-provider-link', code: CREDENTIAL_STORE_UNAVAILABLE_CODE, provider: 'provider' },
    severity: 'error', source: REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading, text: CREDENTIAL_STORE_COPY.unavailable })
}

export const usePullRequestProviderLinksStore = defineStore('pullRequestProviderLinks', {
  actions: {
    setAccountLinkFailure(repoPath: string, message: string, code: string | undefined,
      current: () => boolean, retry: () => Promise<void>): void {
      useMessagesStore().add({ key: linkMessageKey(repoPath),
        identity: { kind: 'repository-provider-link', subject: repoPath }, severity: 'error',
        source: SAVED_PR_VIEW_COPY.accountFailed, text: message,
        failure: { kind: 'repository-provider-link', code },
        action: { label: SAVED_PR_VIEW_COPY.retryAccount, identity: linkMessageKey(repoPath),
          disabled: () => !current(), run: retry } }, { toast: false, replace: true })
    },
    clearAccountLinkFailure(repoPath: string): void {
      useMessagesStore().dismissKey(linkMessageKey(repoPath))
    },
    panelRepositoryState(repoPath: string): PanelRepositoryState {
      const repository = useRepositoryStore()
      const key = `${PANEL_REPOSITORY_MESSAGE_PREFIX}:${repoPath}`
      const identity = repository.repoPath === repoPath && repository.loadState === 'ready'
        && repository.activeTabId !== null
        ? JSON.stringify([repoPath, repository.activeTabId, repository.loadGeneration]) : null
      if (identity !== null && !(repository.refreshState === 'error' && repository.refreshError !== null
        && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.refreshError.code))) {
        useMessagesStore().dismissKey(key)
        return { kind: 'ready', identity }
      }
      if (repository.repoPath === repoPath && repository.loadState === 'loading') return { kind: 'loading' }
      const error = repository.refreshError ?? repository.error
      const state: PanelRepositoryState = repository.error?.code === REPOSITORY_SESSION_ERROR_CODE
        || repository.refreshError?.code === REPOSITORY_SESSION_ERROR_CODE
        ? { kind: 'authorization', message: REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session }
        : error !== null && (REMOTE_SESSION_ERROR_CODES.has(error.code)
          || error.code === REMOTE_SESSION_UNAVAILABLE_ERROR_CODE)
          ? { kind: 'unavailable', scope: 'remoteSession', message: REPOSITORY_PULL_REQUESTS_PANEL_COPY.remoteSessionUnavailable }
          : { kind: 'unavailable', scope: 'repository', message: REPOSITORY_PULL_REQUESTS_PANEL_COPY.repositoryUnavailable }
      const messages = useMessagesStore()
      if (repository.repoPath === repoPath && error !== null) {
        messages.dismissKey(key)
        return state
      }
      if (!messages.items.some(item => item.key === key && item.text === state.message
        && item.failure?.code === error?.code)) messages.add({ key,
        identity: { kind: 'repository-provider-link', subject: JSON.stringify([repoPath, 'repository-readiness']) },
        failure: { kind: 'repository-provider-link', code: error?.code, repository: repoPath },
        severity: 'error', source: REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading, text: state.message }, { toast: false })
      return state
    },
    async resolve(repoPath: string, request: () => Promise<RepositoryProviderLink>, current: () => boolean,
      context: 'panel' | 'account', retry?: () => Promise<void>): Promise<RepositoryProviderLink> {
      const messages = useMessagesStore()
      const source = context === 'panel' ? REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading : SAVED_PR_VIEW_COPY.accountFailed
      const tasks = useBackgroundTasksStore()
      let leaseTask: number | null = null
      try {
        let link: RepositoryProviderLink
        if (context === 'panel') {
          for (let attempt = 0; ; attempt = Math.min(attempt + 1, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT)) {
            try {
              link = await request()
              if (link.kind !== 'error' || !isTransientBusy(link.code)
                || !current()) break
            } catch (reason: unknown) {
              if (!isTransientBusy(ipcErrorCode(reason))
                || !current()) throw reason
            }
            leaseTask ??= tasks.begin({ kind: 'component-progress', phase: 'queued', repoPath,
              subject: SAVED_PR_VIEW_COPY.accountPending, identityKey: repoPath })
            tasks.reveal(leaseTask)
            const delay = Math.min(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS,
              REPOSITORY_PROVIDER_LEASE_RETRY_MS * REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER ** Math.min(attempt, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT))
            await new Promise<void>(resolve => setTimeout(resolve, delay))
          }
        } else link = await request()
        if (!current()) return link
        if (link.kind === 'credentialStoreUnavailable' && link.publishedBy !== 'providers'
          && !isCredentialPending(link.code)) publishCredentialUnavailable()
        if (context === 'panel' && link.kind === 'notLinked') recordNotLinked(repoPath, link.reason)
        if (link.kind === 'error' && link.publishedBy === 'providers') messages.dismissKey(linkMessageKey(repoPath))
        else if (link.kind === 'error' || link.kind === 'unavailable' || link.kind === 'authorization') {
          if (context === 'account' && isTransientBusy(link.code)
            || isNonFailureOperation({ code: link.code })) return link
          if (context === 'account') return link
          messages.add({ key: linkMessageKey(repoPath),
            identity: { kind: 'repository-provider-link', subject: repoPath },
            failure: { kind: 'repository-provider-link', code: link.code },
            severity: 'error', source, text: link.message,
            action: retry === undefined ? undefined : {
              label: BACKGROUND_TASK_COPY.retry, identity: linkMessageKey(repoPath),
              disabled: () => !current(), run: retry,
            } }, { toast: false })
        } else messages.dismissKey(linkMessageKey(repoPath))
        return link
      } catch (reason: unknown) {
        if (context === 'account' && isTransientBusy(ipcErrorCode(reason))
          || isNonFailureOperation(reason)) throw reason
        if (context === 'account') throw reason
        if (current() && ipcErrorCode(reason) === CREDENTIAL_STORE_UNAVAILABLE_CODE) {
          publishCredentialUnavailable()
          throw reason
        }
        if (current()) messages.add({ key: linkMessageKey(repoPath),
          identity: { kind: 'repository-provider-link', subject: repoPath },
          failure: { kind: 'repository-provider-link', code: ipcErrorCode(reason) },
          severity: 'error', source,
          text: errorMessage(reason, context === 'panel' ? REPOSITORY_PULL_REQUESTS_PANEL_COPY.errorHeading
            : SAVED_PR_VIEW_COPY.accountFailed),
          action: retry === undefined ? undefined : {
            label: BACKGROUND_TASK_COPY.retry, identity: linkMessageKey(repoPath),
            disabled: () => !current(), run: retry,
          } }, { toast: false })
        throw reason
      } finally {
        if (leaseTask !== null) tasks.abandon(leaseTask)
      }
    },
    async revalidate(repoPath: string, request: () => Promise<ProviderMapping>, current: () => boolean): Promise<ProviderMapping> {
      const value = await request()
      const messages = useMessagesStore()
      if (current() && value.kind === 'resolved') messages.dismissKey(`${PROVIDER_REVALIDATION_MESSAGE_PREFIX}:${repoPath}`)
      if (current() && value.kind === 'credentialStoreUnavailable' && !isCredentialPending(value)) publishCredentialUnavailable()
      if (current() && value.kind === 'notLinked') recordNotLinked(repoPath, value.reason)
      if (current() && value.kind === 'resolved' && value.mapped.staleRemoteUrl !== null
        && value.mapped.staleRemoteUrl !== undefined) recordStaleRemoteUrl(repoPath, value.mapped.staleRemoteUrl)
      if (current() && value.kind === 'unavailable' && !isTransientBusy(value.code)
        && !isNonFailureOperation(value)) messages.add({
        key: `${PROVIDER_REVALIDATION_MESSAGE_PREFIX}:${repoPath}`,
        identity: { kind: 'repository-provider-link', subject: `${repoPath}:revalidation` },
        severity: 'error', source: REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading, text: value.message,
      }, { toast: false })
      return value
    },
  },
})
