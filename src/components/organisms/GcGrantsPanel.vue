<script setup lang="ts" generic="T">
import { nextTick, onMounted, ref, shallowRef } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcGrantRevocationConfirmation from '@/components/molecules/GcGrantRevocationConfirmation.vue'
import GcGrantRow from '@/components/molecules/GcGrantRow.vue'
import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import type { IpcError } from '@/types/generated/bindings'
import { isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

const props = defineProps<{
  grants: T[]
  identity: (grant: T) => string
  load: () => Promise<void>
  revoke: (grant: T) => Promise<boolean>
  loading: boolean
  loadError: IpcError | null
  staleIdentity: string | null
  ui: string
  loadingText: string
  emptyText: string
  revokeText: string
  revokingText: string
  confirmBody: string
  confirmCancel: string
  confirmConfirm: string
  confirmTitle: (grant: T) => string
  staleNotice: string
}>()

const pendingRevoke = shallowRef<T | null>(null)
const revocationPending = ref(false)
const listingStarted = ref(false)
useStoreStatusTask({ kind: 'component-progress', active: () => listingStarted.value || props.loading,
  subject: () => props.loadingText,
  failure: () => isNonFailureOperation(props.loadError) || isTransientBusy(props.loadError)
    ? null : props.loadError?.message ?? null,
  publishMessage: false })
useBackgroundTasksStore().observeNotices(() => props.staleIdentity, identity => identity === null ? [] : [{
  kind: 'warning', start: { kind: 'component-progress', subject: props.loadingText,
    identityKey: identity }, message: props.staleNotice,
}])

async function loadGrants(): Promise<void> {
  listingStarted.value = true
  try {
    await props.load()
    await nextTick()
  } finally {
    listingStarted.value = false
  }
}

onMounted(() => { void loadGrants() })

function requestRevoke(grant: T): void {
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
  try {
    const revoked = await props.revoke(grant)
    if (revoked) pendingRevoke.value = null
  } finally {
    revocationPending.value = false
  }
}
</script>

<template>
  <section :data-ui="ui" class="flex flex-col gap-gc-16">
    <slot name="header" />
    <div v-if="loadError !== null">
      <GcRepositoryUnavailableState reason="loadFailure" />
    </div>
    <GcEmptyState v-if="!loading && loadError === null && grants.length === 0"
      :data-ui="`${ui}.empty`" icon="folder" :line="emptyText" />
    <ul v-if="grants.length > 0" :data-ui="`${ui}.list`" class="flex flex-col gap-gc-8">
      <GcGrantRow v-for="grant in grants" :key="identity(grant)" :ui="`${ui}.row`">
        <slot name="row" :grant="grant" />
        <template #trailing>
          <slot name="status" :grant="grant" />
          <GcButton :data-ui="`${ui}.row.revoke`" variant="secondary"
            :disabled="revocationPending"
            @click="requestRevoke(grant)">
            {{ revocationPending && pendingRevoke !== null && identity(pendingRevoke) === identity(grant)
              ? revokingText : revokeText }}
          </GcButton>
        </template>
      </GcGrantRow>
    </ul>
    <GcGrantRevocationConfirmation v-if="pendingRevoke !== null"
      :title="confirmTitle(pendingRevoke)" :body="confirmBody" :busy="revocationPending"
      :cancel-label="confirmCancel" :confirm-label="confirmConfirm"
      :ui="`${ui}.confirm`" @cancel="cancelRevoke" @confirm="confirmRevoke" />
  </section>
</template>
