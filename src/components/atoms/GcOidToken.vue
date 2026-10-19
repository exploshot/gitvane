<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { shortOid } from '@/constants/oid'
import { SUBMODULE_COPY as copy } from '@/constants/submodules'

const props = withDefaults(defineProps<{ oid: string; mode?: 'token' | 'short' | 'compact' | 'full'; tooltip?: boolean }>(), { mode: 'token', tooltip: true })
const emit = defineEmits<{ copyError: [oid: string]; copySuccess: [oid: string] }>()
const feedback = ref<'idle' | 'copied'>('idle')
let copyRequest = 0
watch(() => props.oid, () => { copyRequest++; feedback.value = 'idle' }, { flush: 'sync' })
onBeforeUnmount(() => { copyRequest++ })

async function copyOid(): Promise<void> {
  const request = ++copyRequest
  feedback.value = 'idle'
  try {
    await navigator.clipboard.writeText(props.oid)
    if (request === copyRequest) {
      feedback.value = 'copied'
      emit('copySuccess', props.oid)
    }
  } catch {
    if (request === copyRequest) emit('copyError', props.oid)
  }
}
</script>

<template>
  <GcTooltip v-if="mode !== 'token' && mode !== 'full' && tooltip" :text="oid">
    <code data-ui="oid-token.value">{{ shortOid(oid, mode === 'compact' ? 'compact' : 'regular') }}</code>
  </GcTooltip>
  <code v-else-if="mode !== 'token'" data-ui="oid-token.value">{{ mode === 'full' ? oid : shortOid(oid, mode === 'compact' ? 'compact' : 'regular') }}</code>
  <span v-else class="inline-flex items-center gap-gc-4">
    <GcTooltip v-if="tooltip" :text="oid">
      <code data-ui="oid-token.value" class="rounded-gc-3 bg-elev px-gc-4 font-mono text-gc-11 text-tx2">{{ shortOid(oid) }}</code>
    </GcTooltip>
    <code v-else data-ui="oid-token.value" class="rounded-gc-3 bg-elev px-gc-4 font-mono text-gc-11 text-tx2">{{ shortOid(oid) }}</code>
    <GcTooltip v-slot="{ describedBy }" :text="`${copy.copyOid}\n${oid}`">
      <button
        type="button"
        data-ui="oid-token.copy"
        :aria-describedby="describedBy"
        :aria-label="`${copy.copyOid}: ${oid}`"
        class="rounded p-gc-3 text-tx3 hover:bg-elev hover:text-tx focus-visible:outline focus-visible:outline-ac"
        @click="copyOid"
      >
        <GcIcon :name="feedback === 'copied' ? 'check' : 'copy'" size="branch" />
      </button>
    </GcTooltip>
    <span role="status" class="text-gc-10 text-green">{{ feedback === 'copied' ? copy.copied : '' }}</span>
  </span>
</template>
