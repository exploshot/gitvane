<script setup lang="ts">
import GcStatusCode from '@/components/atoms/GcStatusCode.vue'
import GcFilePath from '@/components/molecules/GcFilePath.vue'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import {
  WORKING_TREE_COPY, WORKING_TREE_GROUP_LANES, WORKING_TREE_GROUP_TONES,
  WORKING_TREE_ROW_TEMPLATE, WORKING_TREE_SELECT_TEMPLATE,
} from '@/constants/workingTree'
import type { StatusEntry, WorkingTreeStatus } from '@/types/generated/bindings'

withDefaults(defineProps<{
  group: RepositoryStatusGroup
  entry: StatusEntry
  status: WorkingTreeStatus
  label: string
  selected: boolean
  interactive?: boolean
  as?: string
}>(), { interactive: true, as: 'li' })

const emit = defineEmits<{ select: [] }>()
</script>

<template>
  <component
    :is="as"
    :data-status-group="group"
    :data-working-tree-row="entry.path"
    :data-selected="selected"
    :class="selected ? 'bg-acbg' : 'hover:bg-elev'"
    class="group grid items-center border-b border-bd2 text-gc-12"
    :style="{ gridTemplateColumns: WORKING_TREE_ROW_TEMPLATE, height: `${COMMIT_ROW_HEIGHT_PX}px` }"
  >
    <component
      :is="interactive ? 'button' : 'div'"
      :type="interactive ? 'button' : undefined"
      :aria-label="interactive ? WORKING_TREE_COPY.inspect(label) : undefined"
      :aria-current="interactive && selected ? 'true' : undefined"
      :title="label"
      class="grid h-full min-w-0 items-center text-left"
      :class="interactive ? 'focus-visible:outline focus-visible:outline-ac' : ''"
      :style="{ gridTemplateColumns: WORKING_TREE_SELECT_TEMPLATE }"
      v-on="interactive ? { click: () => emit('select') } : {}"
    >
      <span class="flex min-w-0 items-center gap-gc-6 overflow-hidden px-gc-8">
        <span aria-hidden="true" :class="WORKING_TREE_GROUP_LANES[group]" class="h-gc-11 w-gc-2 shrink-0 rounded-gc-1" />
        <span data-status-group-label :class="WORKING_TREE_GROUP_TONES[group]" class="truncate text-gc-10 uppercase tracking-gc-column">{{ REPOSITORY_STATUS_COPY.groups[group] }}</span>
      </span>
      <span class="flex min-w-0 items-center px-gc-8"><GcStatusCode :status="status" /></span>
      <GcFilePath :path="entry.path" :label="label" class="px-gc-8" />
    </component>
    <span
      :class="selected ? 'opacity-100' : 'opacity-0 focus-within:opacity-100 group-hover:opacity-100'"
      class="flex items-center justify-end px-gc-8"
    >
      <slot name="actions" :entry="entry" />
    </span>
  </component>
</template>
