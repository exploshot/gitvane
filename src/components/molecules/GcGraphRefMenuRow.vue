<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import type { GraphRefEntry } from '@/composables/useGraphRefMenu'
import { GRAPH_REF_KIND_COPY, GRAPH_REF_MENU_ACTION_ATTRIBUTE, GRAPH_REF_MENU_COPY, GRAPH_REF_MENU_ITEM_ATTRIBUTE, GRAPH_REF_MENU_ROW_HEIGHT_PX } from '@/constants/graphRefMenu'
import { REF_ICONS } from '@/constants/repositoryView'

const props = defineProps<{ entry: GraphRefEntry; pending: boolean }>()
const emit = defineEmits<{ act: [entry: GraphRefEntry] }>()
const actionLabel = computed(() => props.entry.action === 'switch' ? GRAPH_REF_MENU_COPY.switchBranch : GRAPH_REF_MENU_COPY.openWorktree)
const detail = computed(() => props.entry.worktreePath === null
  ? GRAPH_REF_KIND_COPY[props.entry.kind]
  : GRAPH_REF_MENU_COPY.worktree(props.entry.worktreePath))
</script>

<template>
  <div
    :[GRAPH_REF_MENU_ITEM_ATTRIBUTE]="entry.fullName" :data-ref-kind="entry.kind" :data-ref-action="entry.action"
    tabindex="-1" role="listitem" :title="entry.fullName"
    class="flex items-center gap-gc-6 px-gc-8 text-gc-11 text-tx focus-visible:outline focus-visible:outline-ac"
    :style="{ height: `${GRAPH_REF_MENU_ROW_HEIGHT_PX}px` }"
  >
    <GcIcon :name="REF_ICONS[entry.tone]" size="chip" class="shrink-0" />
    <span class="flex min-w-0 flex-1 flex-col leading-none">
      <span data-ref-full-name class="truncate">{{ entry.fullName }}</span>
      <small class="truncate text-gc-9 text-tx3">{{ detail }}</small>
    </span>
    <span v-if="entry.isCurrent" data-ref-current class="flex shrink-0 items-center gap-gc-3 text-gc-10 text-teal">
      <GcIcon name="check" size="chip" />{{ GRAPH_REF_MENU_COPY.current }}
    </span>
    <GcIcon v-if="entry.worktreePath !== null" name="worktree" size="chip" data-ref-worktree class="shrink-0 text-teal" />
    <GcButton unstyled
      v-if="entry.action !== 'none'" type="button" :[GRAPH_REF_MENU_ACTION_ATTRIBUTE]="entry.action"
      :disabled="pending" :title="pending ? GRAPH_REF_MENU_COPY.busy : actionLabel"
      class="shrink-0 rounded-gc-4 border border-bd px-gc-6 py-gc-1 text-gc-10 text-tx2 hover:bg-elev disabled:opacity-dimmed focus-visible:outline focus-visible:outline-ac"
      @click="emit('act', entry)"
    >{{ actionLabel }}</GcButton>
    <em v-else-if="!entry.isCurrent" data-ref-read-only class="shrink-0 text-gc-10 not-italic text-tx3">{{ GRAPH_REF_MENU_COPY.readOnly }}</em>
  </div>
</template>
