<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcGrantRow from '@/components/molecules/GcGrantRow.vue'
import { useRemoteDeploymentConsent } from '@/composables/useRemoteDeploymentConsent'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { formatGrantedAt } from '@/constants/repositoryGrants'
import { REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY as copy, remoteDeploymentConsentKey } from '@/constants/remoteDeploymentConsent'
import { SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import type { RemoteDeploymentConsentGrant } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { isSchedulerSaturated } from '@/utils/ipcError'
import { useMessagesStore } from '@/stores/messages'

const {
  grants, unreadableCount, listing, listError, list, revokingKey, staleKey, revoke,
} = useRemoteDeploymentConsent()
useBackgroundStatusTask({ kind: 'component-progress', active: () => listing.value,
  subject: () => copy.loading, failure: () => isSchedulerSaturated(listError.value) ? null : listError.value?.message ?? null })
const pendingRevoke = ref<RemoteDeploymentConsentGrant | null>(null)
const revocationPending = ref(false)
const backgroundTasks = useBackgroundTasksStore()
const messages = useMessagesStore()
watch(unreadableCount, count => {
  if (count > 0) messages.add({ key: `remote-consent-grants:unreadable:${count}`,
    severity: 'warning', source: copy.loading, text: copy.unreadable(count) })
})
watch(staleKey, key => {
  if (key !== null) backgroundTasks.warn({ kind: 'component-progress', subject: copy.loading,
    identityKey: key }, copy.staleNotice)
})

onMounted(list)

function requestRevoke(grant: RemoteDeploymentConsentGrant): void {
  if (revocationPending.value) return
  pendingRevoke.value = grant
}

function cancelRevoke(): void {
  if (revocationPending.value) return
  pendingRevoke.value = null
}

async function confirmRevoke(): Promise<void> {
  const grant = pendingRevoke.value
  if (grant === null || revocationPending.value) return
  revocationPending.value = true
  const target = {
    schemaVersion: grant.schemaVersion, host: grant.host, user: grant.user, port: grant.port,
    ...(grant.proxyCommand == null ? {} : { proxyCommand: grant.proxyCommand }),
    ...(grant.proxyJump == null ? {} : { proxyJump: grant.proxyJump }),
  }
  try {
    if (await revoke(target, remoteDeploymentConsentKey(grant))) pendingRevoke.value = null
  } finally { revocationPending.value = false }
}
</script>

<template>
  <section data-ui="remote-consent-grants" class="flex flex-col gap-gc-16">
    <p data-ui="remote-consent-grants.description" class="gc-settings-description">{{ copy.description }}</p>




    <div v-if="listError !== null"><GcButton data-ui="remote-consent-grants.retry" size="default" variant="secondary" @click="list">{{ copy.retry }}</GcButton></div>


    <GcEmptyState v-if="!listing && listError === null && grants.length === 0" data-ui="remote-consent-grants.empty" icon="folder" :line="copy.empty" />

    <ul v-if="grants.length > 0" data-ui="remote-consent-grants.list" class="flex flex-col gap-gc-8">
      <GcGrantRow v-for="grant in grants" :key="remoteDeploymentConsentKey(grant)" ui="remote-consent-grants.row">
        <p data-ui="remote-consent-grants.row.host" class="truncate font-mono text-gc-13">{{ grant.user ? `${grant.user}@` : '' }}{{ grant.host }}:{{ grant.port === SSH_CONFIG_PORT ? copy.configuredPort : grant.port }}</p>
        <p v-if="grant.proxyCommand" data-ui="remote-consent-grants.row.proxy-command" class="break-all font-mono text-gc-11_5 text-tx2">{{ copy.proxyCommand }}: {{ grant.proxyCommand }}</p>
        <p v-if="grant.proxyJump" data-ui="remote-consent-grants.row.proxy-jump" class="break-all font-mono text-gc-11_5 text-tx2">{{ copy.proxyJump }}: {{ grant.proxyJump }}</p>
        <p data-ui="remote-consent-grants.row.granted" class="text-gc-11_5 text-tx2">{{ copy.granted }}: {{ formatGrantedAt(grant.grantedAtUnixSeconds) }}</p>
        <p data-ui="remote-consent-grants.row.build" class="text-gc-11_5 text-tx2">{{ copy.build }}: {{ grant.artifacts.map(artifact => artifact.binaryVersion).join(', ') }}</p>
        <template #trailing>
          <GcButton
            data-ui="remote-consent-grants.row.revoke"
            variant="secondary"
            :disabled="revocationPending || revokingKey === remoteDeploymentConsentKey(grant)"
            @click="requestRevoke(grant)"
          >{{ revokingKey === remoteDeploymentConsentKey(grant) ? copy.revoking : copy.revoke }}</GcButton>
        </template>
      </GcGrantRow>
    </ul>

    <GcModal v-if="pendingRevoke !== null" open role="alertdialog" :title="copy.confirmTitle(pendingRevoke.host)" @close="cancelRevoke">
      <div class="flex flex-col gap-gc-12">
        <p data-ui="remote-consent-grants.confirm.body" class="text-gc-13 text-tx">{{ copy.confirmBody }}</p>
      </div>
      <template #actions>
        <GcButton data-ui="remote-consent-grants.confirm.cancel" variant="secondary" autofocus :disabled="revocationPending" @click="cancelRevoke">{{ copy.confirmCancel }}</GcButton>
        <GcButton data-ui="remote-consent-grants.confirm.confirm" variant="primary" :disabled="revocationPending" @click="confirmRevoke">{{ copy.confirmConfirm }}</GcButton>
      </template>
    </GcModal>
  </section>
</template>
