<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { IconName } from '@/constants/shell'

withDefaults(defineProps<{ icon: IconName; line: string; detail?: string; layout?: 'inline' | 'stage'; heading?: boolean }>(), { layout: 'inline', heading: false })
</script>

<template>
  <div class="gc-empty-state" :class="`gc-empty-state--${layout}`" data-ui="empty-state">
    <div class="gc-empty-state-message">
      <GcIcon :name="icon" :size="layout === 'stage' ? 'rail' : 'row'" class="text-tx3" />
      <div class="gc-empty-state-copy">
        <h2 v-if="heading" class="text-gc-13">{{ line }}</h2>
        <p v-else class="text-gc-13">{{ line }}</p>
        <p v-if="detail" class="mt-gc-4 text-gc-11_5 text-tx3">{{ detail }}</p>
      </div>
    </div>
    <div v-if="$slots.default" class="gc-empty-state-actions"><slot /></div>
  </div>
</template>

<style scoped>
.gc-empty-state { color: var(--gc-tx2); padding: var(--gc-size-12) var(--gc-size-14); }
.gc-empty-state-message { display: flex; align-items: flex-start; gap: var(--gc-size-12); }
.gc-empty-state-actions { display: flex; align-items: center; gap: var(--gc-size-8); margin-top: var(--gc-size-12); }
.gc-empty-state--inline .gc-empty-state-actions { padding-left: calc(var(--gc-size-17) + var(--gc-size-12)); }
.gc-empty-state--stage { display: flex; flex: 1; flex-direction: column; align-items: center; justify-content: center; min-height: var(--gc-size-120); padding: var(--gc-size-24); text-align: center; }
.gc-empty-state--stage .gc-empty-state-message { flex-direction: column; align-items: center; gap: var(--gc-size-12); }
.gc-empty-state--stage .gc-empty-state-actions { justify-content: center; }
</style>
