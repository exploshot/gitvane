<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { LOCAL_PULL_REQUEST_COPY as copy, LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import { PULL_REQUEST_ERROR_COPY, PULL_REQUEST_ERROR_TOAST_KEYS } from '@/constants/pullRequestErrors'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'

const props = defineProps<{ open: boolean }>()
const emit = defineEmits<{ close: [] }>()
const localPullRequests = useLocalPullRequestsStore()
const repository = useRepositoryStore()
const workspace = useWorkspaceStore()
const shell = useShellStore()
const toasts = useToastStore()
const title = ref('')
const baseRef = ref('')
const headRef = ref('')
const branches = computed(() => repository.localBranches)
const canCreate = computed(() => title.value.trim().length > 0 && baseRef.value.length > 0
  && headRef.value.length > 0 && baseRef.value !== headRef.value && !localPullRequests.creating)

watch(() => props.open, (open) => {
  if (!open) return
  title.value = ''
  baseRef.value = branches.value.find((branch) => branch.isHead)?.name ?? branches.value[0]?.name ?? ''
  headRef.value = branches.value.find((branch) => branch.name !== baseRef.value)?.name ?? ''
  localPullRequests.createError = null
})

function close(): void {
  emit('close')
  localPullRequests.createError = null
}

async function create(): Promise<void> {
  const path = repository.repoPath
  if (path === null || !canCreate.value) return
  const record = await localPullRequests.create(path, {
    title: title.value.trim(), baseRef: baseRef.value, headRef: headRef.value,
  })
  if (record === null) {
    const details = localPullRequests.createError
    if (details !== null) {
      toasts.show({ key: PULL_REQUEST_ERROR_TOAST_KEYS.localCreate, kind: 'error',
        message: PULL_REQUEST_ERROR_COPY.localCreate, details })
      localPullRequests.createError = null
    }
    return
  }
  emit('close')
  workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: record.id }, record.title)
  shell.navigate({ view: 'review', surface: shell.repositorySurface })
}
</script>

<template>
  <GcModal :open="open" :title="copy.createTitle" @close="close">
    <form class="local-pr-form" @submit.prevent="create">
      <GcFormField required :label="copy.titleLabel"><GcTextInput v-model="title" required :maxlength="LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH" /></GcFormField>
      <GcFormField :label="copy.baseLabel">
        <GcSelect v-model="baseRef" required><option v-for="branch in branches" :key="branch.fullName" :value="branch.name">{{ branch.name }}</option></GcSelect>
      </GcFormField>
      <GcFormField :label="copy.headLabel">
        <GcSelect v-model="headRef" required><option v-for="branch in branches" :key="branch.fullName" :value="branch.name">{{ branch.name }}</option></GcSelect>
      </GcFormField>
      <div class="local-pr-form-actions">
        <GcButton @click="close">{{ copy.cancel }}</GcButton>
        <GcButton variant="primary" :disabled="!canCreate" @click="create">{{ copy.create }}</GcButton>
      </div>
    </form>
  </GcModal>
</template>

<style scoped>
.local-pr-form { display: grid; min-width: min(26rem, 80vw); gap: var(--gc-size-12); }
.local-pr-form :deep(input), .local-pr-form :deep(select) { width: 100%; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); background: var(--gc-bg); padding: var(--gc-size-8); color: var(--gc-tx); }
.local-pr-form-actions { display: flex; justify-content: flex-end; gap: var(--gc-size-8); }
</style>
