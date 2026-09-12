<script setup lang="ts">
import { ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { validateAddSubtreeInput } from '@/composables/useSubmodules'
import { SUBMODULE_COPY, SUBTREE_DEFAULT_REF } from '@/constants/submodules'

const props = defineProps<{ namespace: string, pending: boolean }>()
const emit = defineEmits<{ submit: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean] }>()

const prefix = ref('')
const remoteUrl = ref('')
const gitRef = ref(SUBTREE_DEFAULT_REF)
const squash = ref(false)
const validationError = ref<string | null>(null)

function reset(): void {
  prefix.value = ''
  remoteUrl.value = ''
  gitRef.value = SUBTREE_DEFAULT_REF
  squash.value = false
  validationError.value = null
}

function submit(): void {
  const validation = validateAddSubtreeInput(prefix.value, remoteUrl.value)
  validationError.value = validation
  if (validation !== null) return
  emit('submit', prefix.value, remoteUrl.value, gitRef.value.length === 0 ? SUBTREE_DEFAULT_REF : gitRef.value, squash.value)
}

defineExpose({ reset })
</script>

<template>
  <form :data-ui="props.namespace" :aria-label="SUBMODULE_COPY.addSubtreeHeading" class="add-subtree-form" @submit.prevent="submit">
    <p v-if="validationError" role="alert" :data-ui="`${props.namespace}.validation-error`" class="text-red">{{ validationError }}</p>
    <label>
      {{ SUBMODULE_COPY.addSubtreePrefixLabel }}
      <input v-model="prefix" type="text" :data-ui="`${props.namespace}.prefix`" :disabled="pending">
    </label>
    <label>
      {{ SUBMODULE_COPY.addSubtreeRemoteLabel }}
      <input v-model="remoteUrl" type="text" :data-ui="`${props.namespace}.remote-url`" :disabled="pending">
    </label>
    <label>
      {{ SUBMODULE_COPY.addSubtreeRefLabel }}
      <input v-model="gitRef" type="text" :placeholder="SUBTREE_DEFAULT_REF" :data-ui="`${props.namespace}.ref`" :disabled="pending">
    </label>
    <label>
      <input v-model="squash" type="checkbox" :data-ui="`${props.namespace}.squash`" :disabled="pending">
      {{ SUBMODULE_COPY.addSubtreeSquashLabel }}
    </label>
    <GcButton type="submit" :data-ui="`${props.namespace}.submit`" :disabled="pending">{{ SUBMODULE_COPY.addSubtreeSubmit }}</GcButton>
  </form>
</template>

<style scoped>
.add-subtree-form { display: flex; flex-direction: column; gap: var(--gc-size-6); }
</style>
