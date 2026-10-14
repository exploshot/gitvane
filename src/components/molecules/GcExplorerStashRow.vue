<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcExplorerOverlayRow from '@/components/molecules/GcExplorerOverlayRow.vue'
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
  <GcExplorerOverlayRow :data-ui="NAMESPACE" :confirming="confirming">
    <template #confirm>
      <span :data-ui="`${NAMESPACE}.drop-confirm`" class="min-w-0 flex-1 truncate text-red">{{ STASH_COPY.dropConfirm }}</span>
      <GcButton size="row" :data-ui="`${NAMESPACE}.drop-confirm-yes`" :disabled="pending" @click="emit('confirmDrop')">{{ STASH_COPY.dropConfirmYes }}</GcButton>
      <GcButton size="row" variant="ghost" :data-ui="`${NAMESPACE}.drop-confirm-cancel`" @click="emit('cancelDrop')">{{ STASH_COPY.dropConfirmCancel }}</GcButton>
    </template>
    <template #default>
      <GcListRow :full-title="`${message} · ${branch}`"
        v-bind="treeItem ?? {}"
        :data-ui="`${NAMESPACE}.select`"
        class="h-full flex-1 rounded-gc-4"
        density="compact"
        data-tree-focus
        @click="emit('select')"
      >
        <template #leading><GcIcon name="stash" size="nav" /></template>
        <template #title><span :data-ui="`${NAMESPACE}.message`">{{ message }}</span></template>
        <template #meta><span :data-ui="`${NAMESPACE}.detail`" class="block min-w-0 truncate">{{ age ?? branch }}</span></template>
      </GcListRow>
    </template>
    <template #actions>
      <GcButton size="row" variant="ghost" :data-ui="`${NAMESPACE}.apply`" :disabled="pending" @click="emit('apply')">{{ STASH_COPY.apply }}</GcButton>
      <GcButton size="row" variant="ghost" :data-ui="`${NAMESPACE}.pop`" :disabled="pending" @click="emit('pop')">{{ STASH_COPY.pop }}</GcButton>
      <GcButton size="row" variant="ghost" :data-ui="`${NAMESPACE}.drop`" :disabled="pending" @click="emit('requestDrop')">{{ STASH_COPY.drop }}</GcButton>
    </template>
  </GcExplorerOverlayRow>
</template>
