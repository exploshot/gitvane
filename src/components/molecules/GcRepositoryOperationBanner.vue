<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { RepositoryOperation } from '@/composables/useRepositoryOperation'
import { CHERRY_PICK_COPY } from '@/constants/cherryPick'
import { REPOSITORY_HEADER_COPY as copy } from '@/constants/repositoryHeader'

withDefaults(defineProps<{ operation: RepositoryOperation; resolving?: boolean }>(), { resolving: false })
const emit = defineEmits<{ resolve: []; continue: []; abort: []; skip: [] }>()
</script>

<template>
  <div role="status" data-ui="repo.operation" :data-operation-kind="operation.kind" class="operation-banner">
    <GcIcon name="warning" size="control" class="operation-icon" />
    <span class="operation-label">
      <span data-ui="repo.operation.label">{{ operation.label }}</span>
      <span aria-hidden="true" class="operation-dash">—</span>
      <strong data-ui="repo.operation.count">{{ operation.conflicts === null ? copy.conflictsPending : copy.conflictCount(operation.conflicts) }}</strong>
    </span>
    <div class="operation-actions">
      <GcButton v-if="!resolving" size="row" variant="primary" data-ui="repo.operation.resolve" @click="emit('resolve')">{{ copy.resolve }}</GcButton>
      <template v-if="operation.kind !== 'workingTree'">
        <GcButton size="row" data-ui="repo.operation.continue" :disabled="!operation.canContinue" :title="operation.canContinue ? undefined : copy.resolveFirst" @click="emit('continue')">{{ copy.continue }}</GcButton>
        <GcButton v-if="operation.kind === 'cherryPick'" size="row" data-ui="repo.operation.skip" :disabled="!operation.canAbort" @click="emit('skip')">{{ CHERRY_PICK_COPY.skip }}</GcButton>
        <GcButton size="row" variant="dangerGhost" data-ui="repo.operation.abort" :disabled="!operation.canAbort" @click="emit('abort')">{{ copy.abort }}</GcButton>
      </template>
    </div>
  </div>
</template>

<style scoped>
.operation-banner { display: flex; flex: none; align-items: center; gap: var(--gc-size-8); min-height: var(--gc-size-32); padding: var(--gc-size-4) var(--gc-size-6) var(--gc-size-4) var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-amber); border-radius: var(--gc-island-radius); background: var(--gc-running); font-size: var(--gc-size-11); white-space: nowrap; }
.operation-icon { flex: none; color: var(--gc-amber); }
.operation-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; color: var(--gc-tx); }
.operation-dash { margin: 0 var(--gc-size-4); color: var(--gc-tx2); }
.operation-label strong { color: var(--gc-amber); font-weight: 600; }
.operation-actions { display: flex; flex: none; align-items: center; gap: var(--gc-size-6); }
.operation-actions button:disabled { opacity: .5; }
</style>
