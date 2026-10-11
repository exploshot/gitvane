<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { CREDENTIAL_STORE_COPY } from '@/constants/credentialStore'

defineProps<{ retryDisabled?: boolean; showAccountSettings?: boolean }>()
const emit = defineEmits<{ retry: []; openSettings: [] }>()
</script>

<template>
  <GcEmptyState class="credential-waiting-state" icon="key" :line="CREDENTIAL_STORE_COPY.unavailable"
    :detail="CREDENTIAL_STORE_COPY.detail" layout="stage" data-ui="credential-waiting-state">
    <GcButton variant="primary" :disabled="retryDisabled" @click="emit('retry')">{{ CREDENTIAL_STORE_COPY.retryAccounts }}</GcButton>
    <GcButton v-if="showAccountSettings" variant="secondary" @click="emit('openSettings')">{{ CREDENTIAL_STORE_COPY.openAccountSettings }}</GcButton>
  </GcEmptyState>
</template>

<style scoped>
.credential-waiting-state { width: 100%; max-width: var(--gc-size-392); height: 100%; margin: auto; }
</style>
