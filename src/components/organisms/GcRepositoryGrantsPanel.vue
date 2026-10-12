<script setup lang="ts">
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { onMounted, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcGrantRow from '@/components/molecules/GcGrantRow.vue'
import { formatGrantedAt, REPOSITORY_GRANTS_COPY as copy } from '@/constants/repositoryGrants'
import { useRepositoryGrants } from '@/composables/useRepositoryGrants'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import type { RepositoryGrantView } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { isSchedulerSaturated } from '@/utils/ipcError'
import { useMessagesStore } from '@/stores/messages'

const { grants, unreadableCount, authorizing, loading, error, revokingIdentity, staleIdentity, load, revoke, authorize } = useRepositoryGrants()
useBackgroundStatusTask({ kind: 'component-progress', active: () => loading.value,
  subject: () => copy.loading, failure: () => isSchedulerSaturated(error.value) ? null : error.value?.message ?? null })
const pendingRevoke = ref<RepositoryGrantView | null>(null)
const backgroundTasks = useBackgroundTasksStore()
const messages = useMessagesStore()
watch(unreadableCount, count => {
  if (count > 0) messages.add({ key: `repository-grants:unreadable:${count}`,
    severity: 'warning', source: copy.loading, text: copy.unreadable(count) })
})
watch(staleIdentity, identity => {
  if (identity !== null) backgroundTasks.warn({ kind: 'component-progress', subject: copy.loading,
    identityKey: identity }, copy.staleNotice)
})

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
  else if (error.value !== null) messages.add({ key: `repository-grants:revoke:${grant.identity}`,
    severity: 'error', source: copy.revoke, text: error.value.message })
}
</script>

<template>
  <section data-ui="repo.grants" class="flex flex-col gap-gc-16">
    <p data-ui="repo.grants.description" class="text-tx2">{{ copy.description }}</p>


    <p class="text-tx2">{{ copy.authorizationHelp }}</p>
    <GcButton data-ui="repo.grants.authorize" :disabled="authorizing || revokingIdentity !== null" @click="authorize">{{ authorizing ? copy.authorizing : copy.authorize }}</GcButton>


    <div v-if="error !== null"><GcButton data-ui="repo.grants.retry" size="default" variant="secondary" @click="load">{{ copy.retry }}</GcButton></div>


    <GcEmptyState v-if="!loading && error === null && grants.length === 0" data-ui="repo.grants.empty" icon="folder" :line="copy.empty" />

    <ul v-if="grants.length > 0" data-ui="repo.grants.list" class="flex flex-col gap-gc-8">
      <GcGrantRow v-for="grant in grants" :key="grant.identity" ui="repo.grants.row">
        <p data-ui="repo.grants.row.path" class="truncate font-mono text-gc-13">{{ grant.canonicalPath }}</p>
        <p data-ui="repo.grants.row.granted" class="text-gc-11_5 text-tx2">{{ copy.granted }}: {{ formatGrantedAt(grant.grantedAtUnixSeconds) }}</p>
        <template #trailing>
          <GcStatusPill data-ui="repo.grants.row.status" :tone="grant.active ? 'success' : 'neutral'" :label="grant.active ? copy.activeStatus : copy.restoredStatus" />
          <GcButton
            data-ui="repo.grants.row.revoke"
            variant="secondary"
            :disabled="revokingIdentity !== null"
            @click="requestRevoke(grant)"
          >{{ revokingIdentity === grant.identity ? copy.revoking : copy.revoke }}</GcButton>
        </template>
      </GcGrantRow>
    </ul>

    <GcModal v-if="pendingRevoke !== null" open role="alertdialog" :title="copy.confirmTitle(pendingRevoke.canonicalPath)" @close="cancelRevoke">
      <div class="flex flex-col gap-gc-12">
        <p data-ui="repo.grants.confirm.body" class="text-gc-13 text-tx">{{ copy.confirmBody }}</p>
      </div>
      <template #actions>
        <GcButton data-ui="repo.grants.confirm.cancel" variant="secondary" autofocus @click="cancelRevoke">{{ copy.confirmCancel }}</GcButton>
        <GcButton data-ui="repo.grants.confirm.confirm" variant="primary" :disabled="revokingIdentity !== null" @click="confirmRevoke">{{ copy.confirmConfirm }}</GcButton>
      </template>
    </GcModal>
  </section>
</template>
