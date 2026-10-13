<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import type { ExplorerTreeItemAttrs } from '@/composables/explorerTree'
import { relativeShort } from '@/composables/useRelativeTime'
import { STASH_COPY } from '@/constants/stash'
import type { StashEntry } from '@/types/generated/bindings'

const NAMESPACE = 'explorer-stashes.row'

const props = withDefaults(defineProps<{ entry: StashEntry; now: number; pending: boolean; confirming: boolean; treeItem?: ExplorerTreeItemAttrs | null }>(), { treeItem: null })
const emit = defineEmits<{ select: []; apply: []; pop: []; requestDrop: []; confirmDrop: []; cancelDrop: [] }>()

const message = computed(() => props.entry.message.length === 0 ? STASH_COPY.noMessage : props.entry.message)
const branch = computed(() => props.entry.branchName ?? STASH_COPY.noBranch)
const age = computed(() => props.entry.createdAt === null ? null : relativeShort(props.entry.createdAt, props.now))
</script>

<template>
  <div :data-ui="NAMESPACE" class="group relative flex h-full min-w-0 items-center px-gc-4">
    <div v-if="confirming" :data-ui="`${NAMESPACE}.drop-confirm`" class="flex h-full min-w-0 flex-1 items-center gap-gc-4 px-gc-8 text-gc-11">
      <span class="min-w-0 flex-1 truncate text-red">{{ STASH_COPY.dropConfirm }}</span>
      <GcButton size="row" :data-ui="`${NAMESPACE}.drop-confirm-yes`" :disabled="pending" @click="emit('confirmDrop')">{{ STASH_COPY.dropConfirmYes }}</GcButton>
      <GcButton size="row" variant="ghost" :data-ui="`${NAMESPACE}.drop-confirm-cancel`" @click="emit('cancelDrop')">{{ STASH_COPY.dropConfirmCancel }}</GcButton>
    </div>
    <template v-else>
      <GcListRow
        v-bind="treeItem ?? {}"
        :data-ui="`${NAMESPACE}.select`"
        :title="`${message} · ${branch}`"
        class="h-full flex-1 rounded-gc-4"
        density="compact"
        data-tree-focus
        @click="emit('select')"
      >
        <template #leading><GcIcon name="stash" size="nav" /></template>
        <template #title><span :data-ui="`${NAMESPACE}.message`" class="block truncate">{{ message }}</span></template>
        <template #meta><span :data-ui="`${NAMESPACE}.detail`">{{ age ?? branch }}</span></template>
      </GcListRow>
      <div class="pointer-events-none absolute inset-y-0 right-gc-4 flex items-center gap-gc-2 bg-panel pl-gc-4 opacity-0 group-focus-within:pointer-events-auto group-focus-within:opacity-100 group-hover:pointer-events-auto group-hover:opacity-100">
        <GcButton size="row" variant="ghost" :data-ui="`${NAMESPACE}.apply`" :disabled="pending" @click="emit('apply')">{{ STASH_COPY.apply }}</GcButton>
        <GcButton size="row" variant="ghost" :data-ui="`${NAMESPACE}.pop`" :disabled="pending" @click="emit('pop')">{{ STASH_COPY.pop }}</GcButton>
        <GcButton size="row" variant="ghost" :data-ui="`${NAMESPACE}.drop`" :disabled="pending" @click="emit('requestDrop')">{{ STASH_COPY.drop }}</GcButton>
      </div>
    </template>
  </div>
</template>
