<script setup lang="ts">
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { storeToRefs } from 'pinia'
import { computed, nextTick, ref, useId } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcPopover from '@/components/molecules/GcPopover.vue'
import { useStatusPanelPopover } from '@/composables/useStatusPanelPopover'
import { MESSAGE_COPY as copy, MESSAGE_DEDUPE_WINDOW_MS } from '@/constants/messages'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { repositoryTabLabel } from '@/composables/useRepositoryPath'
import { REPOSITORY_TAB_KIND } from '@/constants/workspace'
import { useWorkspaceStore } from '@/stores/workspace'
import { useMessagesStore, type Message } from '@/stores/messages'

const store = useMessagesStore()
const workspace = useWorkspaceStore()
const { items, unread } = storeToRefs(store)
const trigger = ref<InstanceType<typeof GcButton> | null>(null)
const panelId = `gc-messages-${useId()}`
const headingId = `${panelId}-heading`
const { open, style: panelStyle, close, toggle, onKeydown, panel, setPanel } = useStatusPanelPopover(trigger, {
  onOpen: () => store.markRead(),
})
const rows = computed(() => {
  const grouped: { item: Message; members: Message[]; count: number }[] = []
  for (const item of [...items.value].reverse()) {
    const row = item.severity === 'error' && item.source === WORKTREE_COPY.heading
      ? grouped.find(candidate => candidate.item.severity === item.severity
        && candidate.item.source === item.source && candidate.item.text === item.text
        && candidate.item.detail === item.detail
        && candidate.item.failure?.repository === item.failure?.repository
        && candidate.item.failure?.code === item.failure?.code
        && candidate.item.failure?.kind === item.failure?.kind
        && candidate.item.action?.label === item.action?.label
        && candidate.item.timestamp - item.timestamp < MESSAGE_DEDUPE_WINDOW_MS)
      : undefined
    if (row === undefined) grouped.push({ item, members: [item], count: item.count })
    else { row.members.push(item); row.count += item.count }
  }
  return grouped
})

function dismissRow(members: Message[]): void {
  for (const item of members) store.dismiss(item.id)
}

async function actRow(members: Message[]): Promise<void> {
  for (const item of members) if (item.action !== undefined && !item.action.disabled?.()) await store.act(item.id)
}

async function clearAll(): Promise<void> {
  store.clear()
  await nextTick()
  panel.value?.focus()
}

function sourceFor(item: Message): string {
  const repository = item.failure?.repository
  if (repository === undefined || repository === null) return item.source
  const tab = workspace.tabs.find(tab => tab.kind === REPOSITORY_TAB_KIND && tab.repoPath === repository)
  return copy.repositorySource(item.source, tab?.label ?? repositoryTabLabel(repository))
}

</script>

<template>
  <span class="inline-flex shrink-0 items-center" data-ui="messages">
    <GcButton size="trigger" variant="trigger" ref="trigger" type="button" data-ui="messages.trigger" aria-haspopup="dialog"
      :aria-expanded="open" :aria-controls="open ? panelId : undefined"
      :aria-label="`${copy.trigger}: ${copy.unread(unread.error, unread.warning, unread.info)}`"
      @click="toggle"
    >
      <GcIcon name="warning" size="tiny" aria-hidden="true" />
      <span>{{ copy.trigger }}</span>
      <GcStatusPill v-if="unread.error > 0" data-ui="messages.badge" tone="danger" :label="String(unread.error)" aria-hidden="true" />
      <GcStatusPill v-if="unread.warning > 0" data-ui="messages.badge" tone="warning" :label="String(unread.warning)" aria-hidden="true" />
      <GcStatusPill v-if="unread.info > 0" data-ui="messages.badge" tone="info" :label="String(unread.info)" aria-hidden="true" />
    </GcButton>
    <GcPopover :open="open" :anchor="trigger?.getElement()" :label="copy.heading" @element="setPanel" @close="close(true)"
        :id="panelId" :aria-labelledby="headingId"
        data-ui="messages.panel" @keydown="onKeydown"
        class="fixed w-[32rem] overflow-auto p-gc-8 text-gc-12 text-tx focus:outline-none"
        :style="panelStyle"
      >
        <div class="flex items-center justify-between px-gc-4 pb-gc-6">
          <GcSectionHeader :id="headingId" variant="eyebrow" :title="copy.heading" />
          <GcButton size="compact" v-if="items.length > 0" type="button" data-ui="messages.clear" @click="clearAll">{{ copy.clear }}</GcButton>
        </div>
        <GcEmptyState v-if="items.length === 0" data-ui="messages.empty" icon="messageSquare" :line="copy.empty" />
        <ul v-else class="flex flex-col gap-gc-2">
          <li v-for="row in rows" :key="row.item.id" data-ui="messages.item" class="flex flex-col gap-gc-4 rounded-gc-4 px-gc-4 py-gc-6">
            <div class="flex items-center gap-gc-6">
              <GcIcon name="warning" size="tiny" :class="row.item.severity === 'error' ? 'text-red' : row.item.severity === 'warning' ? 'text-amber' : 'text-ac'" aria-hidden="true" />
              <span class="min-w-0 flex-1 truncate font-semibold">{{ sourceFor(row.item) }}</span>
              <span v-if="row.count > 1" class="font-mono text-tx3">{{ row.count }}×</span>
              <GcButton size="iconSmall" variant="mutedIcon" type="button" data-ui="messages.dismiss" :aria-label="copy.dismiss" @click="dismissRow(row.members)">
                <GcIcon name="close" size="tiny" aria-hidden="true" />
              </GcButton>
            </div>
            <p class="whitespace-normal break-words" data-ui="messages.text">{{ row.item.text }}</p>
            <p v-if="row.item.detail && row.item.detail !== row.item.text" class="whitespace-normal break-words font-mono text-gc-11 text-tx2">{{ row.item.detail }}</p>
            <div class="flex items-center justify-between gap-gc-6 text-gc-11 text-tx3">
              <time :datetime="new Date(row.item.timestamp).toISOString()">{{ copy.timestamp(row.item.timestamp) }}</time>
              <div class="flex items-center gap-gc-6">
                <GcButton size="compact" v-if="row.item.action" type="button" data-ui="messages.action" :disabled="row.members.every(item => item.action === undefined || item.busy || item.action.disabled?.())" @click="actRow(row.members)">{{ row.item.action.label }}</GcButton>
                <GcButton size="compact" type="button" data-ui="messages.copy" @click="store.copyDetail(row.item)">{{ copy.copy }}</GcButton>
              </div>
            </div>
          </li>
        </ul>
    </GcPopover>
  </span>
</template>
