<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { REBASE_ACTION_LABELS, REBASE_ACTIONS, REBASE_COPY, REBASE_MOVE } from '@/constants/rebase'
import type { RebaseStep } from '@/types/generated/bindings'

defineProps<{
  step: RebaseStep
  summary: string
  group: string | null
  first: boolean
  last: boolean
  disabled: boolean
}>()
const emit = defineEmits<{
  action: [value: string]
  message: [value: string]
  move: [offset: number]
}>()

function changeAction(event: Event): void {
  if (event.target instanceof HTMLSelectElement) emit('action', event.target.value)
}

function changeMessage(event: Event): void {
  if (event.target instanceof HTMLTextAreaElement) emit('message', event.target.value)
}
</script>

<template>
  <li class="flex flex-col gap-gc-8 rounded-gc-8 border border-bd p-gc-12" :data-rebase-commit="step.commitOid">
    <code class="break-all text-gc-12 text-tx2"><GcOidToken :oid="step.commitOid" mode="full" /></code>
    <p class="whitespace-pre-wrap break-words text-gc-13 text-tx">{{ summary }}</p>
    <GcFormField class="flex flex-col gap-gc-4 text-gc-12 text-tx2" :label="REBASE_COPY.action">
      
      <GcSelect :value="step.action" :disabled="disabled" surface="raised" class="p-gc-6 text-tx" @change="changeAction">
        <option v-for="action in REBASE_ACTIONS" :key="action" :value="action">{{ REBASE_ACTION_LABELS[action] }}</option>
      </GcSelect>
    </GcFormField>
    <GcFormField v-if="step.action === 'reword'" class="flex flex-col gap-gc-4 text-gc-12 text-tx2" :label="REBASE_COPY.message">
      
      <GcTextarea :value="step.message" :disabled="disabled" surface="raised" class="p-gc-6 text-tx" @input="changeMessage" />
    </GcFormField>
    <p v-if="step.action === 'squash' || step.action === 'fixup'" class="border-l border-amber pl-gc-12 text-gc-12 text-amber" data-rebase-group>
      {{ group === null ? REBASE_COPY.missingGroup : `${REBASE_COPY.group} ${group}` }}
    </p>
    <p v-if="step.action === 'drop'" class="text-gc-12 text-tx3">{{ REBASE_COPY.dropped }}</p>
    <div class="flex gap-gc-6">
      <GcButton :disabled="disabled || first" @click="emit('move', REBASE_MOVE.up)">{{ REBASE_COPY.up }}</GcButton>
      <GcButton :disabled="disabled || last" @click="emit('move', REBASE_MOVE.down)">{{ REBASE_COPY.down }}</GcButton>
    </div>
  </li>
</template>
