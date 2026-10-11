<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcCheckbox from '@/components/atoms/GcCheckbox.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { ref } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import { validateAddSubtreeInput } from '@/composables/useSubmodules'
import { SUBMODULE_COPY, SUBTREE_DEFAULT_REF } from '@/constants/submodules'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

const props = defineProps<{ namespace: string, pending: boolean }>()
const emit = defineEmits<{ submit: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean] }>()

const prefix = ref('')
const remoteUrl = ref('')
const gitRef = ref(SUBTREE_DEFAULT_REF)
const squash = ref(false)
const tasks = useBackgroundTasksStore()

function reset(): void {
  prefix.value = ''
  remoteUrl.value = ''
  gitRef.value = SUBTREE_DEFAULT_REF
  squash.value = false
}

function submit(): void {
  const validation = validateAddSubtreeInput(prefix.value, remoteUrl.value)
  if (validation !== null) {
    tasks.recordFailure({ kind: 'component-progress', subject: SUBMODULE_COPY.addSubtreeHeading,
      identityKey: props.namespace }, validation, null, true)
    return
  }
  emit('submit', prefix.value, remoteUrl.value, gitRef.value.length === 0 ? SUBTREE_DEFAULT_REF : gitRef.value, squash.value)
}

defineExpose({ reset })
</script>

<template>
  <form :data-ui="props.namespace" :aria-label="SUBMODULE_COPY.addSubtreeHeading" class="add-subtree-form" @submit.prevent="submit">

    <GcFormField :label="SUBMODULE_COPY.addSubtreePrefixLabel">
      
      <GcTextInput v-model="prefix" type="text" :data-ui="`${props.namespace}.prefix`" :disabled="pending" />
    </GcFormField>
    <GcFormField :label="SUBMODULE_COPY.addSubtreeRemoteLabel">
      
      <GcTextInput v-model="remoteUrl" type="text" :data-ui="`${props.namespace}.remote-url`" :disabled="pending" />
    </GcFormField>
    <GcFormField :label="SUBMODULE_COPY.addSubtreeRefLabel">
      
      <GcTextInput v-model="gitRef" type="text" :placeholder="SUBTREE_DEFAULT_REF" :data-ui="`${props.namespace}.ref`" :disabled="pending" />
    </GcFormField>
    <GcFormField :label="SUBMODULE_COPY.addSubtreeSquashLabel" inline>
      <GcCheckbox v-model="squash" :label="SUBMODULE_COPY.addSubtreeSquashLabel" :data-ui="`${props.namespace}.squash`" :disabled="pending" />
      
    </GcFormField>
    <GcButton type="submit" :data-ui="`${props.namespace}.submit`" :disabled="pending">{{ SUBMODULE_COPY.addSubtreeSubmit }}</GcButton>
  </form>
</template>

<style scoped>
.add-subtree-form { display: flex; flex-direction: column; gap: var(--gc-size-6); }
</style>
