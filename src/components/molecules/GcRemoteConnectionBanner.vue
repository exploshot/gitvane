<script setup lang="ts">
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTechnicalDetails from '@/components/molecules/GcTechnicalDetails.vue'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { remoteConnectionBannerVisible, remoteLossDetails } from '@/composables/remoteConnectionPresentation'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { REMOTE_CONNECTION_BANNER_COPY, WORKSPACE_TAB_REMOTE_FALLBACK_HOST } from '@/constants/remoteConnect'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'

const props = defineProps<{ repoPath: string | null; unavailableReason?: string | null }>()

const connections = useRemoteConnectionsStore()
const navigation = useRepositoryNavigation()

const record = computed(() => isRemoteRepository(props.repoPath) ? connections.recordFor(props.repoPath) : null)
const repositoryUnavailable = computed(() => props.unavailableReason !== null && props.unavailableReason !== undefined
  && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(props.unavailableReason))
const visible = computed(() => record.value !== null
  && (repositoryUnavailable.value || remoteConnectionBannerVisible(record.value.health)))
const host = computed(() => record.value?.host ?? WORKSPACE_TAB_REMOTE_FALLBACK_HOST)
const message = computed(() => {
  const health = record.value?.health
  if (health === undefined) return ''
  if (health.status === 'reconnecting') return REMOTE_CONNECTION_BANNER_COPY.reconnecting(host.value)
  if (health.status === 'disconnected') return REMOTE_CONNECTION_BANNER_COPY[health.reason](host.value)
  if (repositoryUnavailable.value) return REMOTE_CONNECTION_BANNER_COPY.repositoryUnavailable(host.value)
  return ''
})

const lossDetails = computed(() => {
  const health = record.value?.health
  return health?.status === 'disconnected' && health.cause !== null ? remoteLossDetails(health.cause) : null
})

async function connectAgain(): Promise<void> {
  const current = record.value
  if (current === null || connections.connecting) return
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
    <span class="min-w-0 flex-1 truncate">{{ message }}</span>
    <button
      v-if="record?.health.status === 'disconnected' || repositoryUnavailable"
      type="button"
      data-ui="remote-connection.connect-again"
      :disabled="connections.connecting"
      class="remote-connection-connect-again"
      @click="connectAgain"
    >
      {{ connections.connecting ? REMOTE_CONNECTION_BANNER_COPY.connectAgainPending : REMOTE_CONNECTION_BANNER_COPY.connectAgain }}
    </button>
    <GcTechnicalDetails
      v-if="lossDetails !== null"
      :text="lossDetails"
      class="remote-connection-loss-details"
      data-ui="remote-connection.loss-details"
    />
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
.remote-connection-loss-details { flex: 0 0 100%; }
.remote-connection-connect-again {
  flex: none;
  border-radius: var(--gc-size-4);
  padding: var(--gc-size-2) var(--gc-size-8);
  border: var(--gc-size-1) solid var(--gc-bd);
  color: var(--gc-tx);
}
.remote-connection-connect-again:disabled { opacity: var(--gc-dimmed); cursor: default; }
</style>
