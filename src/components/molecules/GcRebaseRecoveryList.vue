<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { REBASE_COPY, REBASE_RECOVERY_PHASES } from '@/constants/rebase'
import type { RebaseRecovery, RebaseRecoveryUnavailable } from '@/types/generated/bindings'

defineProps<{ recoveries: readonly RebaseRecovery[]; unavailableRecoveries: readonly RebaseRecoveryUnavailable[]; loading: boolean; ready: boolean; busy: boolean; selectedPath: string | null }>()
const emit = defineEmits<{ refresh: []; select: [path: string] }>()
</script>

<template>
  <section :aria-label="REBASE_COPY.recoveries" class="flex flex-col gap-gc-8 rounded-gc-8 border border-bd p-gc-12">
    <div class="flex items-center justify-between gap-gc-8">
      <GcSectionHeader variant="panel" as="h3" :title="REBASE_COPY.recoveries" />
      <GcButton :disabled="busy || loading" data-rebase-recoveries-refresh @click="emit('refresh')">{{ REBASE_COPY.discover }}</GcButton>
    </div>
    <GcEmptyState v-if="ready && recoveries.length === 0 && unavailableRecoveries.length === 0" icon="clock" :line="REBASE_COPY.noRecoveries" />
    <ul class="flex flex-col gap-gc-8">
      <li v-for="recovery in recoveries" :key="recovery.execution.pause!.sequencerPath" class="flex min-w-0 items-center gap-gc-8" :data-rebase-recovery="recovery.phase">
        <div class="min-w-0 flex-1 text-gc-12 text-tx2">
          <p>{{ REBASE_RECOVERY_PHASES[recovery.phase] }}</p>
          <p class="break-all font-mono">{{ recovery.execution.pause!.sequencerPath }}</p>
          <p v-if="recovery.detail">{{ recovery.detail }}</p>
        </div>
        <GcButton :disabled="busy || loading" :aria-pressed="selectedPath === recovery.execution.pause!.sequencerPath" @click="emit('select', recovery.execution.pause!.sequencerPath)">{{ REBASE_COPY.inspectRecovery }}</GcButton>
      </li>
    </ul>
  </section>
</template>
