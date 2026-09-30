<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { DETAIL_SHA_LENGTH } from '@/constants/repositoryView'
import { SUBMODULE_COPY as copy } from '@/constants/submodules'
import { useToastStore } from '@/stores/toasts'

const props = defineProps<{ oid: string }>()
const feedback = ref<'idle' | 'copied'>('idle')
const toasts = useToastStore()
const COPY_FAILURE_TOAST_KEY = 'oid-copy-failure'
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
    if (request === copyRequest) toasts.show({ key: COPY_FAILURE_TOAST_KEY, kind: 'error', message: copy.copyFailed })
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
    <span role="status" class="text-gc-10 text-green">{{ feedback === 'copied' ? copy.copied : '' }}</span>
  </span>
</template>
