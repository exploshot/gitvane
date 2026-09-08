<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { DETAIL_SHA_LENGTH } from '@/constants/repositoryView'
import { SUBMODULE_COPY as copy } from '@/constants/submodules'

const props = defineProps<{ oid: string }>()
const feedback = ref<'idle' | 'copied' | 'failed'>('idle')
let copyRequest = 0
watch(() => props.oid, () => { copyRequest++; feedback.value = 'idle' }, { flush: 'sync' })
onBeforeUnmount(() => { copyRequest++ })

async function copyOid(): Promise<void> {
  const request = ++copyRequest
  feedback.value = 'idle'
  try {
    await navigator.clipboard.writeText(props.oid)
    if (request === copyRequest) feedback.value = 'copied'
  } catch {
    if (request === copyRequest) feedback.value = 'failed'
  }
}
</script>

<template>
  <span class="inline-flex items-center gap-gc-4">
    <code data-ui="oid-token.value" :title="oid" class="rounded-gc-3 bg-elev px-gc-4 font-mono text-gc-11 text-tx2">{{ oid.slice(0, DETAIL_SHA_LENGTH) }}</code>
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
    <span role="status" class="text-gc-10" :class="feedback === 'failed' ? 'text-red' : 'text-green'">{{ feedback === 'idle' ? '' : feedback === 'copied' ? copy.copied : copy.copyFailed }}</span>
  </span>
</template>
