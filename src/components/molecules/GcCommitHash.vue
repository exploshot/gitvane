<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'

import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { COMMIT_HASH_COPY as copy } from '@/constants/commitHash'
import { DETAIL_SHA_LENGTH } from '@/constants/repositoryView'
import { useToastStore } from '@/stores/toasts'

const props = defineProps<{ sha: string; explanation?: string }>()
const emit = defineEmits<{ navigate: [sha: string] }>()
const feedback = ref<'idle' | 'copied'>('idle')
let copyRequest = 0
watch(() => props.sha, () => { copyRequest++; feedback.value = 'idle' }, { flush: 'sync' })
onBeforeUnmount(() => { copyRequest++ })

async function copyHash(): Promise<void> {
  const request = ++copyRequest
  feedback.value = 'idle'
  try {
    await navigator.clipboard.writeText(props.sha)
    if (request === copyRequest) feedback.value = 'copied'
  } catch {
    if (request === copyRequest) useToastStore().show({ key: `commit-hash:${props.sha}`, kind: 'error', message: copy.failed })
  }
}
</script>

<template>
  <span class="inline-flex flex-wrap items-center gap-gc-4">
    <GcTooltip v-slot="{ describedBy }" :text="[explanation, copy.reveal, sha].filter(Boolean).join('\n')">
      <button type="button" data-ui="commit-hash.reveal" class="rounded text-ac2 underline decoration-dotted underline-offset-2 hover:text-tx focus-visible:outline focus-visible:outline-ac"
        :aria-describedby="describedBy" :aria-label="`${copy.reveal}: ${sha}`" @click="emit('navigate', sha)">
        {{ sha.slice(0, DETAIL_SHA_LENGTH) }}
      </button>
    </GcTooltip>
    <GcTooltip v-slot="{ describedBy }" :text="`${copy.copy}\n${sha}`">
      <button type="button" data-ui="commit-hash.copy" class="rounded p-gc-4 text-tx3 hover:bg-elev hover:text-tx focus-visible:outline focus-visible:outline-ac"
        :aria-describedby="describedBy" :aria-label="`${copy.copy}: ${sha}`" @click="copyHash">
        <GcIcon :name="feedback === 'copied' ? 'check' : 'copy'" size="branch" />
      </button>
    </GcTooltip>
    <span v-if="feedback === 'copied'" role="status" class="text-green">{{ copy.copied }}</span>
  </span>
</template>
