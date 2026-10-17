import { defineStore } from 'pinia'

import type { ProviderMapping } from '@/composables/providerRepositoryMappingCache'
import type { RepositoryProviderLink } from '@/composables/repositoryProviderLink'
import type { NotLinkedReason } from '@/constants/repositoryPullRequestsPanel'
import { PROVIDER_STALE_REMOTE_TASK_IDENTITY, REPOSITORY_PULL_REQUESTS_PANEL_COPY } from '@/constants/repositoryPullRequestsPanel'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { StaleRemoteUrl } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'

const REPOSITORY_PROVIDER_LINK_MESSAGE_PREFIX = 'repository-provider-link'
const PROVIDER_REVALIDATION_MESSAGE_PREFIX = 'provider-revalidation'

function linkMessageKey(repoPath: string): string {
  return `${REPOSITORY_PROVIDER_LINK_MESSAGE_PREFIX}:${repoPath}`
}

export const usePullRequestProviderLinksStore = defineStore('pullRequestProviderLinks', {
  actions: {
    async resolve(repoPath: string, request: () => Promise<RepositoryProviderLink>, current: () => boolean,
      context: 'panel' | 'account'): Promise<RepositoryProviderLink> {
      const messages = useMessagesStore()
      const source = context === 'panel' ? REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading : SAVED_PR_VIEW_COPY.accountFailed
      try {
        const link = await request()
        if (!current()) return link
        if (link.kind === 'error' || link.kind === 'unavailable' || link.kind === 'authorization') {
          messages.add({ key: linkMessageKey(repoPath),
            identity: { kind: 'repository-provider-link', subject: repoPath },
            failure: { kind: 'repository-provider-link', code: link.code },
            severity: 'error', source, text: link.message }, { toast: false })
        } else messages.dismissKey(linkMessageKey(repoPath))
        return link
      } catch (reason: unknown) {
        if (current()) messages.add({ key: linkMessageKey(repoPath),
          identity: { kind: 'repository-provider-link', subject: repoPath },
          failure: { kind: 'repository-provider-link', code: ipcErrorCode(reason) },
          severity: 'error', source,
          text: errorMessage(reason, context === 'panel' ? REPOSITORY_PULL_REQUESTS_PANEL_COPY.errorHeading
            : SAVED_PR_VIEW_COPY.accountFailed) }, { toast: false })
        throw reason
      }
    },
    async revalidate(repoPath: string, request: () => Promise<ProviderMapping>, current: () => boolean): Promise<ProviderMapping> {
      const value = await request()
      if (current() && value.kind === 'unavailable') useMessagesStore().add({
        key: `${PROVIDER_REVALIDATION_MESSAGE_PREFIX}:${repoPath}`,
        identity: { kind: 'repository-provider-link', subject: `${repoPath}:revalidation` },
        severity: 'error', source: REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading, text: value.message,
      }, { toast: false })
      return value
    },
    reportNotLinked(repoPath: string, reason: NotLinkedReason): void {
      useBackgroundTasksStore().warn({ kind: 'component-progress', repoPath,
        subject: REPOSITORY_PULL_REQUESTS_PANEL_COPY.notLinkedHeading, identityKey: reason },
      REPOSITORY_PULL_REQUESTS_PANEL_COPY.notLinkedReason[reason])
    },
    reportStaleRemoteUrl(repoPath: string, stale: StaleRemoteUrl): void {
      useBackgroundTasksStore().warn({ kind: 'component-progress', repoPath,
        subject: REPOSITORY_PULL_REQUESTS_PANEL_COPY.heading, identityKey: PROVIDER_STALE_REMOTE_TASK_IDENTITY },
      REPOSITORY_PULL_REQUESTS_PANEL_COPY.staleRemoteUrl(stale.remoteFullPath, stale.currentFullPath))
    },
  },
})
