<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { onBeforeUnmount, ref, watch } from 'vue'

import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import { COMMIT_HASH_COPY as copy } from '@/constants/commitHash'

const props = defineProps<{ sha: string; explanation?: string }>()
const emit = defineEmits<{ navigate: [sha: string]; copyFailure: [sha: string]; copySuccess: [sha: string] }>()
const feedback = ref<'idle' | 'copied'>('idle')
let copyRequest = 0
watch(() => props.sha, () => { copyRequest++; feedback.value = 'idle' }, { flush: 'sync' })
onBeforeUnmount(() => { copyRequest++ })

async function copyHash(): Promise<void> {
  const request = ++copyRequest
  feedback.value = 'idle'
  try {
    await navigator.clipboard.writeText(props.sha)
    if (request === copyRequest) {
      feedback.value = 'copied'
      emit('copySuccess', props.sha)
    }
  } catch {
    if (request === copyRequest) emit('copyFailure', props.sha)
  }
}
</script>

<template>
  <span class="inline-flex flex-wrap items-center gap-gc-4">
    <GcTooltip v-slot="{ describedBy }" :text="[explanation, copy.reveal, sha].filter(Boolean).join('\n')">
      <GcButton size="text" variant="softLink" type="button" data-ui="commit-hash.reveal" class="decoration-dotted underline-offset-2 hover:text-tx"
        :aria-describedby="describedBy" :aria-label="`${copy.reveal}: ${sha}`" @click="emit('navigate', sha)">
        <GcOidToken :oid="sha" mode="short" :tooltip="false" />
      </GcButton>
    </GcTooltip>
    <GcTooltip v-slot="{ describedBy }" :text="`${copy.copy}\n${sha}`">
      <GcButton size="iconSmall" variant="mutedIcon" type="button" data-ui="commit-hash.copy"
        :aria-describedby="describedBy" :aria-label="`${copy.copy}: ${sha}`" @click="copyHash">
        <GcIcon :name="feedback === 'copied' ? 'check' : 'copy'" size="branch" />
      </GcButton>
    </GcTooltip>
    <span v-if="feedback === 'copied'" role="status" class="text-green">{{ copy.copied }}</span>
  </span>
</template>
