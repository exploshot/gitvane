import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { REPOSITORY_TAB_KIND } from '@/constants/workspace'
import type { RemoteConnectionRecord } from '@/stores/remoteConnections'
import type { WorkspaceTab } from '@/stores/workspace'

export function workspaceTabDisplayLabel(tab: WorkspaceTab, connection: RemoteConnectionRecord | null): string {
  return tab.kind === REPOSITORY_TAB_KIND && isRemoteRepository(tab.repoPath) && connection !== null
    ? connection.label
    : tab.label
}
