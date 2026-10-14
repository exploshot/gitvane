<script setup lang="ts" generic="T">
import { nextTick, onMounted, ref, shallowRef, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcGrantRevocationConfirmation from '@/components/molecules/GcGrantRevocationConfirmation.vue'
import GcGrantRow from '@/components/molecules/GcGrantRow.vue'
import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import type { IpcError } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { isSchedulerSaturated } from '@/utils/ipcError'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'

const props = defineProps<{
  grants: T[]
  identity: (grant: T) => string
  load: () => Promise<void>
  revoke: (grant: T) => Promise<boolean>
  loading: boolean
  loadError: IpcError | null
  revokeError: IpcError | null
  unreadableCount: number
  staleIdentity: string | null
  ui: string
  loadingText: string
  emptyText: string
  retryText: string
  revokeText: string
  revokingText: string
  confirmBody: string
  confirmCancel: string
  confirmConfirm: string
  confirmTitle: (grant: T) => string
  unreadableText: (count: number) => string
  unreadableKey: (count: number) => string
  staleNotice: string
  revokeErrorKey: (grant: T) => string
}>()

const pendingRevoke = shallowRef<T | null>(null)
const revocationPending = ref(false)
const listingStarted = ref(false)
const backgroundTasks = useBackgroundTasksStore()
const messages = useMessagesStore()

useBackgroundStatusTask({ kind: 'component-progress', active: () => listingStarted.value || props.loading,
  subject: () => props.loadingText,
  failure: () => isSchedulerSaturated(props.loadError) ? null : props.loadError?.message ?? null })

watch(() => props.unreadableCount, count => {
  if (count > 0) messages.add({ key: props.unreadableKey(count), severity: 'warning',
    source: props.loadingText, text: props.unreadableText(count) })
})

watch(() => props.staleIdentity, identity => {
  if (identity !== null) backgroundTasks.warn({ kind: 'component-progress',
    subject: props.loadingText, identityKey: identity }, props.staleNotice)
})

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
    else if (props.revokeError !== null) messages.add({ key: props.revokeErrorKey(grant),
      severity: 'error', source: props.revokeText, text: props.revokeError.message })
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
      <GcButton :data-ui="`${ui}.retry`" size="default" variant="secondary" @click="loadGrants">{{ retryText }}</GcButton>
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
