<script setup lang="ts">
import type { IpcError } from '@/types/generated/bindings'

defineProps<{
  namespace: string
  state: 'idle' | 'loading' | 'ready' | 'error'
  error: IpcError | null
  count: number
  loadingText: string
  emptyText: string
}>()
</script>

<template>
  <div :data-ui="`${namespace}.list`">
    <p v-if="state === 'loading'" role="status" class="explorer-async-note">{{ loadingText }}</p>
    <p v-else-if="state === 'error'" role="alert" :data-ui="`${namespace}.error`" class="explorer-async-note text-red">{{ error?.message }}</p>
    <template v-else-if="state === 'ready'">
      <p v-if="count === 0" :data-ui="`${namespace}.empty`" class="explorer-async-note">{{ emptyText }}</p>
      <slot />
    </template>
  </div>
</template>

<style scoped>
.explorer-async-note { padding: var(--gc-size-4) var(--gc-size-12); font-size: var(--gc-size-11); color: var(--gc-tx2); }
.explorer-async-note.text-red { color: var(--gc-red); }
</style>
