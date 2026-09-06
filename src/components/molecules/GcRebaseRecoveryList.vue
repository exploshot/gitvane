<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { REBASE_COPY, REBASE_RECOVERY_PHASES } from '@/constants/rebase'
import type { IpcError, RebaseRecovery } from '@/types/generated/bindings'

defineProps<{ recoveries: readonly RebaseRecovery[]; loading: boolean; ready: boolean; busy: boolean; error: IpcError | null; selectedPath: string | null }>()
const emit = defineEmits<{ refresh: []; select: [path: string] }>()
</script>

<template>
  <section :aria-label="REBASE_COPY.recoveries" class="flex flex-col gap-gc-8 rounded-gc-8 border border-bd p-gc-12">
    <div class="flex items-center justify-between gap-gc-8">
      <h3 class="text-gc-13 font-semibold text-tx">{{ REBASE_COPY.recoveries }}</h3>
      <GcButton :disabled="busy || loading" data-rebase-recoveries-refresh @click="emit('refresh')">{{ REBASE_COPY.discover }}</GcButton>
    </div>
    <p v-if="loading" class="text-gc-12 text-tx3">{{ REBASE_COPY.discovering }}</p>
    <p v-if="error" role="alert" class="text-gc-12 text-red">{{ error.code }}: {{ error.message }}</p>
    <p v-else-if="ready && recoveries.length === 0" class="text-gc-12 text-tx3">{{ REBASE_COPY.noRecoveries }}</p>
    <ul class="flex flex-col gap-gc-8">
      <li v-for="recovery in recoveries" :key="recovery.execution.pause!.sequencerPath" class="flex min-w-0 items-center gap-gc-8" :data-rebase-recovery="recovery.phase">
        <div class="min-w-0 flex-1 text-gc-12 text-tx2">
          <p>{{ REBASE_RECOVERY_PHASES[recovery.phase] }}</p>
          <p class="break-all font-mono">{{ recovery.execution.pause!.sequencerPath }}</p>
        </div>
        <GcButton :disabled="busy || loading" :aria-pressed="selectedPath === recovery.execution.pause!.sequencerPath" @click="emit('select', recovery.execution.pause!.sequencerPath)">{{ REBASE_COPY.inspectRecovery }}</GcButton>
      </li>
    </ul>
  </section>
</template>
