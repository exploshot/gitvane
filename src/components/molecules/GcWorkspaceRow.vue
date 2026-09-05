<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import { WORKSPACE_ICON_TONES, WORKSPACE_ROW_STATES } from '@/constants/repositoryView'
import type { WorkspaceRowState, WorkspaceTone } from '@/constants/repositoryView'
import type { IconName } from '@/constants/shell'

withDefaults(defineProps<{
  label: string
  icon: IconName
  tone?: WorkspaceTone
  state?: WorkspaceRowState
}>(), { tone: 'muted', state: 'default' })
</script>

<template>
  <div
    :data-row-state="state"
    :class="WORKSPACE_ROW_STATES[state]"
    class="flex h-gc-29 items-center gap-gc-9 px-gc-12 text-gc-13"
  >
    <GcIcon :name="icon" size="nav" :class="WORKSPACE_ICON_TONES[tone]" />
    <span :class="state === 'default' ? '' : 'font-semibold'" :title="label" class="min-w-0 truncate">{{ label }}</span>
    <span class="ml-auto flex shrink-0 items-center gap-gc-6"><slot /></span>
  </div>
</template>
