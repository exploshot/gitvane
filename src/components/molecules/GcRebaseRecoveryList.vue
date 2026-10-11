<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { REBASE_COPY, REBASE_RECOVERY_PHASES, REBASE_RECOVERY_UNAVAILABLE_REASONS } from '@/constants/rebase'
import type { IpcError, RebaseRecovery, RebaseRecoveryUnavailable } from '@/types/generated/bindings'
import { isSchedulerSaturated } from '@/utils/ipcError'

defineProps<{ recoveries: readonly RebaseRecovery[]; unavailableRecoveries: readonly RebaseRecoveryUnavailable[]; loading: boolean; ready: boolean; busy: boolean; error: IpcError | null; selectedPath: string | null }>()
const emit = defineEmits<{ refresh: []; select: [path: string] }>()
</script>

<template>
  <section :aria-label="REBASE_COPY.recoveries" class="flex flex-col gap-gc-8 rounded-gc-8 border border-bd p-gc-12">
    <div class="flex items-center justify-between gap-gc-8">
      <h3 class="text-gc-13 font-semibold text-tx">{{ REBASE_COPY.recoveries }}</h3>
      <GcButton :disabled="busy || loading" data-rebase-recoveries-refresh @click="emit('refresh')">{{ REBASE_COPY.discover }}</GcButton>
    </div>
    <p v-if="error && !isSchedulerSaturated(error)" role="alert" class="text-gc-12 text-red">{{ error.code }}: {{ error.message }}</p>
    <p v-else-if="ready && recoveries.length === 0 && unavailableRecoveries.length === 0" class="text-gc-12 text-tx3">{{ REBASE_COPY.noRecoveries }}</p>
    <ul class="flex flex-col gap-gc-8">
      <li v-for="recovery in recoveries" :key="recovery.execution.pause!.sequencerPath" class="flex min-w-0 items-center gap-gc-8" :data-rebase-recovery="recovery.phase">
        <div class="min-w-0 flex-1 text-gc-12 text-tx2">
          <p>{{ REBASE_RECOVERY_PHASES[recovery.phase] }}</p>
          <p class="break-all font-mono">{{ recovery.execution.pause!.sequencerPath }}</p>
        </div>
        <GcButton :disabled="busy || loading" :aria-pressed="selectedPath === recovery.execution.pause!.sequencerPath" @click="emit('select', recovery.execution.pause!.sequencerPath)">{{ REBASE_COPY.inspectRecovery }}</GcButton>
      </li>
      <li v-for="recovery in unavailableRecoveries" :key="recovery.registrationPath" class="flex min-w-0 flex-col gap-gc-4 text-gc-12" :data-rebase-recovery-unavailable="recovery.reason">
        <p class="text-amber">{{ REBASE_RECOVERY_UNAVAILABLE_REASONS[recovery.reason] }}</p>
        <p class="break-all font-mono text-tx2">{{ recovery.sequencerPath || recovery.registrationPath }}</p>
        <p class="break-words text-tx2">{{ recovery.detail }}</p>
      </li>
    </ul>
  </section>
</template>
