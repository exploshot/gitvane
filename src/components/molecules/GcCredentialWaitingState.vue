<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { CREDENTIAL_STORE_COPY } from '@/constants/credentialStore'

defineProps<{ retryDisabled?: boolean; showAccountSettings?: boolean; compact?: boolean }>()
const emit = defineEmits<{ retry: []; openSettings: [] }>()
</script>

<template>
  <GcEmptyState class="credential-waiting-state" :class="{ 'credential-waiting-state--compact': compact }"
    icon="key" :line="CREDENTIAL_STORE_COPY.unavailable"
    :detail="CREDENTIAL_STORE_COPY.detail" :layout="compact ? 'inline' : 'stage'" data-ui="credential-waiting-state" role="status">
    <GcButton variant="primary" :disabled="retryDisabled" @click="emit('retry')">{{ CREDENTIAL_STORE_COPY.retryAccounts }}</GcButton>
    <GcButton v-if="showAccountSettings" variant="secondary" @click="emit('openSettings')">{{ CREDENTIAL_STORE_COPY.openAccountSettings }}</GcButton>
  </GcEmptyState>
</template>

<style scoped>
.credential-waiting-state { width: 100%; max-width: var(--gc-size-392); height: 100%; margin: auto; }
.credential-waiting-state--compact { max-width: none; height: auto; margin: 0; }
</style>
