<script setup lang="ts">
import { onMounted, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { useRemoteDeploymentConsent } from '@/composables/useRemoteDeploymentConsent'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { formatGrantedAt } from '@/constants/repositoryGrants'
import { REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY as copy, remoteDeploymentConsentKey } from '@/constants/remoteDeploymentConsent'
import { SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import type { RemoteDeploymentConsentGrant } from '@/types/generated/bindings'
import { isSchedulerSaturated } from '@/utils/ipcError'

const {
  grants, unreadableCount, listing, listError, list, revokingKey, staleKey, revoke,
} = useRemoteDeploymentConsent()
useBackgroundStatusTask({ kind: 'component-progress', active: () => listing.value,
  subject: () => copy.loading, failure: () => isSchedulerSaturated(listError.value) ? null : listError.value?.message ?? null })
const pendingRevoke = ref<RemoteDeploymentConsentGrant | null>(null)
const revocationPending = ref(false)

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
    <p data-ui="remote-consent-grants.description" class="text-tx2">{{ copy.description }}</p>

    <div v-if="unreadableCount > 0" data-ui="remote-consent-grants.recovery" role="alert" class="text-red">
      {{ copy.unreadable(unreadableCount) }}
    </div>


    <div v-if="listError !== null && !isSchedulerSaturated(listError)" data-ui="remote-consent-grants.error" role="alert" class="flex items-center gap-gc-8 text-red">
      <span>{{ copy.loadErrorPrefix }}{{ listError.message }}</span>
      <GcButton data-ui="remote-consent-grants.retry" size="default" variant="secondary" @click="list">{{ copy.retry }}</GcButton>
    </div>

    <p v-if="staleKey !== null" data-ui="remote-consent-grants.stale-notice" role="status" class="text-tx2">{{ copy.staleNotice }}</p>

    <p v-if="!listing && listError === null && grants.length === 0" data-ui="remote-consent-grants.empty" class="text-tx2">{{ copy.empty }}</p>

    <ul v-if="grants.length > 0" data-ui="remote-consent-grants.list" class="flex flex-col gap-gc-8">
      <li
        v-for="grant in grants" :key="remoteDeploymentConsentKey(grant)" data-ui="remote-consent-grants.row"
        class="flex min-w-0 items-center gap-gc-12 rounded-gc-8 border border-bd p-gc-10"
      >
        <div class="min-w-0 flex-1">
          <p data-ui="remote-consent-grants.row.host" class="truncate font-mono text-gc-13">{{ grant.user ? `${grant.user}@` : '' }}{{ grant.host }}:{{ grant.port === SSH_CONFIG_PORT ? copy.configuredPort : grant.port }}</p>
          <p v-if="grant.proxyCommand" data-ui="remote-consent-grants.row.proxy-command" class="break-all font-mono text-gc-11_5 text-tx2">{{ copy.proxyCommand }}: {{ grant.proxyCommand }}</p>
          <p v-if="grant.proxyJump" data-ui="remote-consent-grants.row.proxy-jump" class="break-all font-mono text-gc-11_5 text-tx2">{{ copy.proxyJump }}: {{ grant.proxyJump }}</p>
          <p data-ui="remote-consent-grants.row.granted" class="text-gc-11_5 text-tx2">{{ copy.granted }}: {{ formatGrantedAt(grant.grantedAtUnixSeconds) }}</p>
          <p data-ui="remote-consent-grants.row.build" class="text-gc-11_5 text-tx2">{{ copy.build }}: {{ grant.artifacts.map(artifact => artifact.binaryVersion).join(', ') }}</p>
        </div>
        <GcButton
          data-ui="remote-consent-grants.row.revoke"
          variant="secondary"
          :disabled="revocationPending || revokingKey === remoteDeploymentConsentKey(grant)"
          @click="requestRevoke(grant)"
        >{{ revokingKey === remoteDeploymentConsentKey(grant) ? copy.revoking : copy.revoke }}</GcButton>
      </li>
    </ul>

    <GcModal v-if="pendingRevoke !== null" open role="alertdialog" :title="copy.confirmTitle(pendingRevoke.host)" @close="cancelRevoke">
      <div class="flex flex-col gap-gc-12">
        <p data-ui="remote-consent-grants.confirm.body" class="text-gc-13 text-tx">{{ copy.confirmBody }}</p>
        <div class="flex gap-gc-8">
          <GcButton data-ui="remote-consent-grants.confirm.cancel" variant="secondary" autofocus :disabled="revocationPending" @click="cancelRevoke">{{ copy.confirmCancel }}</GcButton>
          <GcButton data-ui="remote-consent-grants.confirm.confirm" variant="primary" :disabled="revocationPending" @click="confirmRevoke">{{ copy.confirmConfirm }}</GcButton>
        </div>
      </div>
    </GcModal>
  </section>
</template>
