<script setup lang="ts">
import GcGrantsPanel from '@/components/organisms/GcGrantsPanel.vue'
import { formatGrantedAt } from '@/constants/repositoryGrants'
import {
  REMOTE_DEPLOYMENT_CONSENT_GRANTS_COPY as copy,
  remoteDeploymentConsentKey,
} from '@/constants/remoteDeploymentConsent'
import { SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import { useRemoteDeploymentConsent } from '@/composables/useRemoteDeploymentConsent'
import type { RemoteDeploymentConsentGrant } from '@/types/generated/bindings'

const {
  grants, unreadableCount, listing, listError, list, staleKey, revoke: revokeGrant,
} = useRemoteDeploymentConsent()

function revokeErrorKey(grant: RemoteDeploymentConsentGrant): string {
  return `remote-consent-grants:revoke:${remoteDeploymentConsentKey(grant)}`
}

async function revoke(grant: RemoteDeploymentConsentGrant): Promise<boolean> {
  const target = {
    schemaVersion: grant.schemaVersion,
    host: grant.host,
    user: grant.user,
    port: grant.port,
    ...(grant.proxyCommand == null ? {} : { proxyCommand: grant.proxyCommand }),
    ...(grant.proxyJump == null ? {} : { proxyJump: grant.proxyJump }),
  }
  return revokeGrant(target, remoteDeploymentConsentKey(grant))
}
</script>

<template>
  <GcGrantsPanel :grants="grants" :identity="remoteDeploymentConsentKey"
    :load="list" :revoke="revoke" :loading="listing"
    :load-error="listError" :revoke-error="listError"
    :unreadable-count="unreadableCount" :stale-identity="staleKey"
    ui="remote-consent-grants" :loading-text="copy.loading" :empty-text="copy.empty"
    :retry-text="copy.retry" :revoke-text="copy.revoke" :revoking-text="copy.revoking"
    :confirm-body="copy.confirmBody" :confirm-cancel="copy.confirmCancel"
    :confirm-confirm="copy.confirmConfirm" :confirm-title="grant => copy.confirmTitle(grant.host)"
    :unreadable-text="copy.unreadable" :unreadable-key="count => `remote-consent-grants:unreadable:${count}`"
    :stale-notice="copy.staleNotice" :revoke-error-key="revokeErrorKey">
    <template #header>
      <p data-ui="remote-consent-grants.description" class="gc-settings-description">
        {{ copy.description }}
      </p>
    </template>
    <template #row="{ grant }">
      <p data-ui="remote-consent-grants.row.host" class="truncate font-mono text-gc-13">
        {{ grant.user ? `${grant.user}@` : '' }}{{ grant.host }}:{{ grant.port === SSH_CONFIG_PORT ? copy.configuredPort : grant.port }}
      </p>
      <p v-if="grant.proxyCommand" data-ui="remote-consent-grants.row.proxy-command"
        class="break-all font-mono text-gc-11_5 text-tx2">
        {{ copy.proxyCommand }}: {{ grant.proxyCommand }}
      </p>
      <p v-if="grant.proxyJump" data-ui="remote-consent-grants.row.proxy-jump"
        class="break-all font-mono text-gc-11_5 text-tx2">
        {{ copy.proxyJump }}: {{ grant.proxyJump }}
      </p>
      <p data-ui="remote-consent-grants.row.granted" class="text-gc-11_5 text-tx2">
        {{ copy.granted }}: {{ formatGrantedAt(grant.grantedAtUnixSeconds) }}
      </p>
      <p data-ui="remote-consent-grants.row.build" class="text-gc-11_5 text-tx2">
        {{ copy.build }}: {{ grant.artifacts.map(artifact => artifact.binaryVersion).join(', ') }}
      </p>
    </template>
  </GcGrantsPanel>
</template>
