<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import {
  LOCAL_PULL_REQUEST_COPY as copy,
  LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH,
  shortLocalOid,
} from '@/constants/localPullRequests'
import { PULL_REQUEST_ERROR_COPY, PULL_REQUEST_ERROR_TOAST_KEYS } from '@/constants/pullRequestErrors'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'
import type { LocalPullRequestRecord } from '@/types/generated/bindings'

const localPullRequests = useLocalPullRequestsStore()
const repository = useRepositoryStore()
const workspace = useWorkspaceStore()
const shell = useShellStore()
const toasts = useToastStore()
const dialogOpen = ref(false)
const title = ref('')
const baseRef = ref('')
const headRef = ref('')
const repoPath = computed(() => repository.repoPath)
const branches = computed(() => repository.localBranches)
const canCreate = computed(() => title.value.trim().length > 0 && baseRef.value.length > 0
  && headRef.value.length > 0 && baseRef.value !== headRef.value && !localPullRequests.creating)

function resetDraft(): void {
  title.value = ''
  baseRef.value = branches.value.find((branch) => branch.isHead)?.name ?? branches.value[0]?.name ?? ''
  headRef.value = branches.value.find((branch) => branch.name !== baseRef.value)?.name ?? ''
  localPullRequests.createError = null
}

function openDialog(): void {
  resetDraft()
  dialogOpen.value = true
}

function closeDialog(): void {
  dialogOpen.value = false
  localPullRequests.createError = null
}

function openReview(record: LocalPullRequestRecord): void {
  const path = repoPath.value
  if (path === null) return
  workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: record.id }, record.title)
  shell.navigate({ view: 'review', surface: shell.repositorySurface })
}

async function create(): Promise<void> {
  const path = repoPath.value
  if (path === null || !canCreate.value) return
  const record = await localPullRequests.create(path, {
    title: title.value.trim(),
    baseRef: baseRef.value,
    headRef: headRef.value,
  })
  if (record === null) {
    const details = localPullRequests.createError
    if (details !== null) {
      toasts.show({
        key: PULL_REQUEST_ERROR_TOAST_KEYS.localCreate,
        kind: 'error',
        message: PULL_REQUEST_ERROR_COPY.localCreate,
        details,
      })
      localPullRequests.createError = null
    }
    return
  }
  dialogOpen.value = false
  openReview(record)
}

watch(repoPath, (path) => {
  if (path !== null) void localPullRequests.load(path)
}, { immediate: true })

watch(() => localPullRequests.error, (details) => {
  if (details === null) return
  toasts.show({
    key: `${PULL_REQUEST_ERROR_TOAST_KEYS.localLoad}:${repoPath.value ?? ''}`,
    kind: 'error',
    message: PULL_REQUEST_ERROR_COPY.localLoad,
    details,
  })
})
</script>

<template>
  <GcCard class="local-pr-card">
    <header class="local-pr-header">
      <div>
        <h2>{{ copy.title }}</h2>
        <p>{{ copy.description }}</p>
      </div>
      <GcButton :disabled="repoPath === null || branches.length < 2" @click="openDialog">
        <GcIcon name="plus" size="control" />{{ copy.create }}
      </GcButton>
    </header>
    <p v-if="repoPath === null" class="local-pr-state">{{ copy.noRepository }}</p>
    <p v-else-if="branches.length < 2" class="local-pr-state">{{ copy.noBranches }}</p>
    <template v-if="repoPath !== null">
      <p v-if="localPullRequests.loading" class="local-pr-state" role="status">{{ copy.loading }}</p>
      <div v-else-if="localPullRequests.error" class="local-pr-load-error" role="status">
        <p>{{ PULL_REQUEST_ERROR_COPY.localLoad }}</p>
        <GcButton @click="localPullRequests.load(repoPath)">{{ copy.refresh }}</GcButton>
      </div>
      <p v-else-if="localPullRequests.loaded && localPullRequests.records.length === 0" class="local-pr-state">
        {{ copy.empty }}
      </p>
      <ul v-else-if="localPullRequests.loaded" class="local-pr-list">
        <li v-for="record in localPullRequests.records" :key="record.id" data-ui="local-pr.row">
          <div class="local-pr-row-main">
            <GcIcon name="pullRequests" size="control" />
            <div>
              <strong>{{ record.title }}</strong>
              <p>{{ shortLocalOid(record.base_oid) }} → {{ shortLocalOid(record.head_oid) }}</p>
            </div>
          </div>
          <span class="local-pr-state-badge">{{ copy.state[record.state] }}</span>
          <GcButton size="row" @click="openReview(record)">{{ copy.open }}</GcButton>
        </li>
      </ul>
    </template>
  </GcCard>
  <GcModal :open="dialogOpen" :title="copy.createTitle" @close="closeDialog">
    <form class="local-pr-form" @submit.prevent="create">
      <label>{{ copy.titleLabel }}
        <input v-model="title" required :maxlength="LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH">
      </label>
      <label>{{ copy.baseLabel }}
        <select v-model="baseRef" required>
          <option v-for="branch in branches" :key="branch.fullName" :value="branch.name">{{ branch.name }}</option>
        </select>
      </label>
      <label>{{ copy.headLabel }}
        <select v-model="headRef" required>
          <option v-for="branch in branches" :key="branch.fullName" :value="branch.name">{{ branch.name }}</option>
        </select>
      </label>
      <p v-if="baseRef === headRef && baseRef.length > 0" role="alert">{{ copy.sameBranch }}</p>
      <div class="local-pr-form-actions">
        <GcButton @click="closeDialog">{{ copy.cancel }}</GcButton>
        <GcButton variant="primary" :disabled="!canCreate" @click="create">{{ copy.create }}</GcButton>
      </div>
    </form>
  </GcModal>
</template>

<style scoped>
.local-pr-card { padding: var(--gc-size-16); }
.local-pr-header { display: flex; align-items: flex-start; justify-content: space-between; gap: var(--gc-size-16); }
.local-pr-header h2 { font-size: var(--gc-size-16); font-weight: 650; }
.local-pr-header p, .local-pr-state { color: var(--gc-tx3); font-size: var(--gc-size-12); }
.local-pr-list { display: grid; margin-top: var(--gc-size-14); }
.local-pr-list li { display: flex; align-items: center; gap: var(--gc-size-12); padding-block: var(--gc-size-10); border-top: var(--gc-size-1) solid var(--gc-bd); }
.local-pr-row-main { display: flex; min-width: 0; flex: 1; align-items: center; gap: var(--gc-size-10); }
.local-pr-row-main div { min-width: 0; }
.local-pr-row-main strong { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.local-pr-row-main p { color: var(--gc-tx3); font-family: var(--gc-font-mono); font-size: var(--gc-size-11); }
.local-pr-state-badge { border-radius: var(--gc-size-10); background: var(--gc-elev2); padding: var(--gc-size-3) var(--gc-size-8); font-size: var(--gc-size-10_5); }
.local-pr-load-error { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); margin-top: var(--gc-size-12); color: var(--gc-tx3); font-size: var(--gc-size-12); }
.local-pr-form { display: grid; min-width: min(26rem, 80vw); gap: var(--gc-size-12); }
.local-pr-form label { display: grid; gap: var(--gc-size-6); font-size: var(--gc-size-12); }
.local-pr-form input, .local-pr-form select { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-7); background: var(--gc-bg); padding: var(--gc-size-8); color: var(--gc-tx); }
.local-pr-form [role='alert'] { color: var(--gc-red); font-size: var(--gc-size-12); }
.local-pr-form-actions { display: flex; justify-content: flex-end; gap: var(--gc-size-8); }
</style>
