<script setup lang="ts">
import { onMounted, ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { formatGrantedAt, REPOSITORY_GRANTS_COPY as copy } from '@/constants/repositoryGrants'
import { useRepositoryGrants } from '@/composables/useRepositoryGrants'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import type { RepositoryGrantView } from '@/types/generated/bindings'
import { isSchedulerSaturated } from '@/utils/ipcError'

const { grants, unreadableCount, authorizing, loading, error, revokingIdentity, staleIdentity, load, revoke, authorize } = useRepositoryGrants()
useBackgroundStatusTask({ kind: 'component-progress', active: () => loading.value,
  subject: () => copy.loading, failure: () => isSchedulerSaturated(error.value) ? null : error.value?.message ?? null })
const pendingRevoke = ref<RepositoryGrantView | null>(null)

onMounted(load)

function requestRevoke(grant: RepositoryGrantView): void {
  if (revokingIdentity.value !== null) return
  pendingRevoke.value = grant
}

function cancelRevoke(): void {
  pendingRevoke.value = null
}

async function confirmRevoke(): Promise<void> {
  const grant = pendingRevoke.value
  if (grant === null || revokingIdentity.value !== null) return
  const revoked = await revoke(grant.identity)
  if (revoked) pendingRevoke.value = null
}
</script>

<template>
  <section data-ui="repo.grants" class="flex flex-col gap-gc-16">
    <p data-ui="repo.grants.description" class="text-tx2">{{ copy.description }}</p>

    <div v-if="unreadableCount > 0" data-ui="repo.grants.recovery" role="alert" class="text-red">
      {{ copy.unreadable(unreadableCount) }}
    </div>
    <p class="text-tx2">{{ copy.authorizationHelp }}</p>
    <GcButton data-ui="repo.grants.authorize" :disabled="authorizing || revokingIdentity !== null" @click="authorize">{{ authorizing ? copy.authorizing : copy.authorize }}</GcButton>


    <div v-if="error !== null && !isSchedulerSaturated(error)" data-ui="repo.grants.error" role="alert" class="flex items-center gap-gc-8 text-red">
      <span>{{ copy.loadErrorPrefix }}{{ error.message }}</span>
      <GcButton data-ui="repo.grants.retry" size="default" variant="secondary" @click="load">{{ copy.retry }}</GcButton>
    </div>

    <p v-if="staleIdentity !== null" data-ui="repo.grants.stale-notice" role="status" class="text-tx2">{{ copy.staleNotice }}</p>

    <p v-if="!loading && error === null && grants.length === 0" data-ui="repo.grants.empty" class="text-tx2">{{ copy.empty }}</p>

    <ul v-if="grants.length > 0" data-ui="repo.grants.list" class="flex flex-col gap-gc-8">
      <li v-for="grant in grants" :key="grant.identity" data-ui="repo.grants.row" class="flex min-w-0 items-center gap-gc-12 rounded-gc-8 border border-bd p-gc-10">
        <div class="min-w-0 flex-1">
          <p data-ui="repo.grants.row.path" class="truncate font-mono text-gc-13">{{ grant.canonicalPath }}</p>
          <p data-ui="repo.grants.row.granted" class="text-gc-11_5 text-tx2">{{ copy.granted }}: {{ formatGrantedAt(grant.grantedAtUnixSeconds) }}</p>
        </div>
        <GcStatusPill data-ui="repo.grants.row.status" :tone="grant.active ? 'passed' : 'neutral'" :label="grant.active ? copy.activeStatus : copy.restoredStatus" />
        <GcButton
          data-ui="repo.grants.row.revoke"
          variant="secondary"
          :disabled="revokingIdentity !== null"
          @click="requestRevoke(grant)"
        >{{ revokingIdentity === grant.identity ? copy.revoking : copy.revoke }}</GcButton>
      </li>
    </ul>

    <GcModal v-if="pendingRevoke !== null" open role="alertdialog" :title="copy.confirmTitle(pendingRevoke.canonicalPath)" @close="cancelRevoke">
      <div class="flex flex-col gap-gc-12">
        <p data-ui="repo.grants.confirm.body" class="text-gc-13 text-tx">{{ copy.confirmBody }}</p>
        <div class="flex gap-gc-8">
          <GcButton data-ui="repo.grants.confirm.cancel" variant="secondary" autofocus @click="cancelRevoke">{{ copy.confirmCancel }}</GcButton>
          <GcButton data-ui="repo.grants.confirm.confirm" variant="primary" :disabled="revokingIdentity !== null" @click="confirmRevoke">{{ copy.confirmConfirm }}</GcButton>
        </div>
      </div>
    </GcModal>
  </section>
</template>
