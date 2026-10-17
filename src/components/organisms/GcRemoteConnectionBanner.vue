<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { remoteConnectionBannerVisible } from '@/composables/remoteConnectionPresentation'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { REMOTE_CONNECTION_BANNER_COPY } from '@/constants/remoteConnect'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REPOSITORY_TAB_KIND } from '@/constants/workspace'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useWorkspaceStore } from '@/stores/workspace'

const props = defineProps<{ repoPath: string | null; unavailableReason?: string | null }>()

const connections = useRemoteConnectionsStore()
const navigation = useRepositoryNavigation()
const dashboard = useDashboardRepositoriesStore()
const workspace = useWorkspaceStore()

const record = computed(() => isRemoteRepository(props.repoPath) ? connections.recordFor(props.repoPath) : null)
const recentPath = computed(() => {
  const tab = props.repoPath === null ? null : workspace.repositoryTabFor(props.repoPath)
  return tab?.kind === REPOSITORY_TAB_KIND ? tab.recentPath ?? null : null
})
const repositoryUnavailable = computed(() => props.unavailableReason !== null && props.unavailableReason !== undefined
  && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(props.unavailableReason))
const visible = computed(() => record.value !== null
  && (repositoryUnavailable.value || remoteConnectionBannerVisible(record.value.health)))
async function connectAgain(): Promise<void> {
  const current = record.value
  if (current === null || connections.connecting) return
  if (recentPath.value !== null) {
    await dashboard.retryRemoteRecent(recentPath.value)
    return
  }
  const catalog = await connections.connectAgain(current.endpoint)
  const binding = catalog?.repositories[0]
  if (binding !== undefined) await navigation.openPath(binding.endpoint)
}
</script>

<template>
  <div
    v-if="visible"
    role="status"
    data-ui="remote-connection.banner"
    class="remote-connection-banner"
  >
    <GcIcon name="remote" size="control" />
    <GcButton size="sm"
      v-if="record?.health.status === 'disconnected' || repositoryUnavailable"
      type="button"
      data-ui="remote-connection.connect-again"
      :disabled="connections.connecting"
      class="shrink-0"
      @click="connectAgain"
    >
      {{ recentPath === null && connections.connecting ? REMOTE_CONNECTION_BANNER_COPY.connectAgainPending : REMOTE_CONNECTION_BANNER_COPY.connectAgain }}
    </GcButton>
  </div>
</template>

<style scoped>
.remote-connection-banner {
  display: flex;
  flex: none;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--gc-size-8);
  padding: var(--gc-size-4) var(--gc-size-12);
  font-size: var(--gc-size-11_5);
  color: var(--gc-red);
  border-bottom: var(--gc-size-1) solid var(--gc-bd);
}
</style>
