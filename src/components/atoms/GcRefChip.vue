<script setup lang="ts">
import { getActivePinia } from 'pinia'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { REF_ICONS, REF_TONES } from '@/constants/repositoryView'
import { BRANCH_DRAG_MARKER, BRANCH_DRAG_MIME } from '@/constants/branchIntegration'
import type { RefTone } from '@/constants/repositoryView'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import type { BranchRef } from '@/types/generated/bindings'

const props = defineProps<{ label: string; tone: RefTone; branch?: BranchRef; worktreeTitle?: string }>()
const integration = getActivePinia() === undefined ? null : useBranchIntegrationStore()
const local = () => props.branch?.kind === 'localBranch'

function start(event: DragEvent): void {
  if (!local() || props.branch === undefined || integration === null) { event.preventDefault(); return }
  event.stopPropagation()
  event.dataTransfer?.setData(BRANCH_DRAG_MIME, BRANCH_DRAG_MARKER)
  if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move'
  void integration.start(props.branch)
}
function over(event: DragEvent): void {
  if (props.branch === undefined || integration === null || integration.candidate(props.branch.fullName) === null) return
  event.preventDefault()
  event.stopPropagation()
}
function drop(event: DragEvent): void {
  if (props.branch === undefined || integration === null || integration.candidate(props.branch.fullName) === null) return
  event.preventDefault()
  event.stopPropagation()
  void integration.drop(props.branch.fullName)
}
</script>

<template>
  <span
    :draggable="local()"
    :data-integration-target="branch?.fullName"
    :title="branch === undefined ? undefined : integration?.targetReason(branch.fullName) ?? undefined"
    :data-valid-drop="branch !== undefined && integration?.validTarget(branch.fullName) === true"
    :data-ref-tone="tone"
    :class="[REF_TONES[tone], branch !== undefined && integration?.validTarget(branch.fullName) === true ? 'ring-2 ring-teal' : '']"
    class="inline-flex h-gc-19 w-full min-w-0 items-center gap-gc-5 rounded-gc-5 border px-gc-7 text-gc-11 font-semibold leading-none"
    @dragstart="start" @dragend="integration?.end()" @dragover="over" @drop="drop"
  >
    <GcIcon class="shrink-0" :name="REF_ICONS[tone]" size="chip" />
    <span class="min-w-0 truncate">{{ label }}</span>
    <span v-if="worktreeTitle" :title="worktreeTitle" data-worktree-marker class="text-teal"><GcIcon name="worktree" size="tiny" /></span>
  </span>
</template>
