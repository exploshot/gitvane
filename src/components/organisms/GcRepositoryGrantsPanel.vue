<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcGrantsPanel from '@/components/organisms/GcGrantsPanel.vue'
import { formatGrantedAt, REPOSITORY_GRANTS_COPY as copy } from '@/constants/repositoryGrants'
import { useRepositoryGrants } from '@/composables/useRepositoryGrants'
import type { RepositoryGrantView } from '@/types/generated/bindings'

const { grants, authorizing, loading, error, revokingIdentity, staleIdentity, unreadableCount, load, revoke, authorize } = useRepositoryGrants()

function revokeErrorKey(grant: RepositoryGrantView): string {
  return `repository-grants:revoke:${grant.identity}`
}
</script>

<template>
  <GcGrantsPanel :grants="grants" :identity="grant => grant.identity"
    :load="load" :revoke="grant => revoke(grant.identity)" :loading="loading"
    :load-error="error" :revoke-error="error"
    :unreadable-count="unreadableCount" :stale-identity="staleIdentity"
    ui="repo.grants" :loading-text="copy.loading" :empty-text="copy.empty"
    :retry-text="copy.retry" :revoke-text="copy.revoke" :revoking-text="copy.revoking"
    :confirm-body="copy.confirmBody" :confirm-cancel="copy.confirmCancel"
    :confirm-confirm="copy.confirmConfirm" :confirm-title="grant => copy.confirmTitle(grant.canonicalPath)"
    :unreadable-text="copy.unreadable" :unreadable-key="count => `repository-grants:unreadable:${count}`"
    :stale-notice="copy.staleNotice" :revoke-error-key="revokeErrorKey">
    <template #header>
      <p data-ui="repo.grants.description" class="text-tx2">{{ copy.description }}</p>
      <p class="text-tx2">{{ copy.authorizationHelp }}</p>
      <GcButton data-ui="repo.grants.authorize"
        :disabled="authorizing || revokingIdentity !== null"
        @click="authorize">
        {{ authorizing ? copy.authorizing : copy.authorize }}
      </GcButton>
    </template>
    <template #row="{ grant }">
      <p data-ui="repo.grants.row.path" class="truncate font-mono text-gc-13">{{ grant.canonicalPath }}</p>
      <p data-ui="repo.grants.row.granted" class="text-gc-11_5 text-tx2">
        {{ copy.granted }}: {{ formatGrantedAt(grant.grantedAtUnixSeconds) }}
      </p>
    </template>
    <template #status="{ grant }">
      <GcStatusPill data-ui="repo.grants.row.status"
        :tone="grant.active ? 'success' : 'neutral'"
        :label="grant.active ? copy.activeStatus : copy.restoredStatus" />
    </template>
  </GcGrantsPanel>
</template>
