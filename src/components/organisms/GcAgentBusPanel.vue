<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { AGENT_BUS_COPY } from '@/constants/agentBus'
import { useAgentBusStore } from '@/stores/agentBus'
import type { BusConversationEntry, BusPrincipalId, MailboxMode } from '@/types/generated/bindings'

const props = defineProps<{ principalId: BusPrincipalId | null }>()
const bus = useAgentBusStore()
const draft = ref('')
const selected = computed(() => bus.selectedConversation)
const modes: readonly MailboxMode[] = ['accept', 'hold', 'refuse']
useBackgroundStatusTask({ kind: 'component-progress', active: () => bus.phase === 'loading',
  subject: () => AGENT_BUS_COPY.loading, identityKey: () => props.principalId === null ? null : String(props.principalId),
  failure: () => bus.error })

watch(() => props.principalId, principal => { void bus.open(principal) }, { immediate: true })
onBeforeUnmount(() => bus.stop())

function changeMode(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const mode = event.target.value
  if (mode === 'accept' || mode === 'hold' || mode === 'refuse') void bus.setMode(mode)
}

async function reply(): Promise<void> {
  if (draft.value.trim().length === 0) return
  await bus.reply(draft.value)
  if (bus.phase === 'ready') draft.value = ''
}

function releaseHeld(entry: BusConversationEntry): void {
  if (entry.delivery !== null) void bus.releaseHeld(entry.delivery.id)
}
</script>

<template>
  <GcSurface variant="island" class="p-gc-14" data-ui="agent-bus.panel">
    <GcSectionHeader variant="panel" :title="AGENT_BUS_COPY.title" />
    <div v-if="bus.phase === 'unavailable'" data-ui="agent-bus.unavailable" />
    <div v-else-if="bus.phase === 'loading'" />
    <div v-else-if="bus.phase === 'error'"><GcButton @click="bus.open(principalId)">{{ AGENT_BUS_COPY.retry }}</GcButton></div>
    <template v-else-if="bus.phase === 'ready'">
      <GcFormField class="block text-gc-12 text-tx2" :label="AGENT_BUS_COPY.mailbox">
        
        <GcSelect :value="bus.mailboxMode" :disabled="bus.pending" data-ui="agent-bus.mode" @change="changeMode">
          <option value="" disabled>{{ AGENT_BUS_COPY.unknownMode }}</option>
          <option v-for="mode in modes" :key="mode" :value="mode">{{ AGENT_BUS_COPY[mode] }}</option>
        </GcSelect>
      </GcFormField>
      <div class="mt-gc-12 grid gap-gc-12 md:grid-cols-2">
        <nav :aria-label="AGENT_BUS_COPY.title">
          <GcEmptyState v-if="bus.threads.length === 0" icon="agents" :line="AGENT_BUS_COPY.empty" />
          <ul v-else>
            <li v-for="thread in bus.threads" :key="thread.id">
              <GcListRow :full-title="thread.id" density="compact" :selected="bus.selectedThreadId === thread.id" :data-ui="`agent-bus.thread.${thread.id}`" @click="bus.selectThread(thread.id)">
                <template #title>{{ thread.id }}</template>
                <template #meta>{{ thread.messages.length }}</template>
              </GcListRow>
            </li>
          </ul>
          <GcButton v-if="bus.hasMore" size="row" data-ui="agent-bus.more" @click="bus.loadMore">{{ AGENT_BUS_COPY.more }}</GcButton>
        </nav>
        <section data-ui="agent-bus.thread" :aria-label="AGENT_BUS_COPY.selectThread">
          <p v-if="bus.reviewBridge?.threadId === bus.selectedThreadId" data-ui="agent-bus.review-ref">
            {{ bus.reviewBridge.reviewRef }} · {{ bus.reviewBridge.principalId }}
          </p>
          <GcEmptyState v-if="bus.selectedThreadId === null" icon="messageSquare" :line="AGENT_BUS_COPY.selectThread" layout="stage" />
          <template v-else>
            <ol class="grid gap-gc-8">
              <li v-for="item in selected" :key="item.message.id" class="rounded border border-bd p-gc-8">
                <strong class="text-gc-11_5 text-tx3">{{ item.message.sender }}</strong>
                <pre class="whitespace-pre-wrap break-words font-sans text-gc-12" data-ui="agent-bus.body">{{ item.message.body }}</pre>
                <ul v-if="item.receipts.length > 0" :aria-label="AGENT_BUS_COPY.receipt">
                  <li v-for="receipt in item.receipts" :key="receipt.id" data-ui="agent-bus.receipt">
                    {{ receipt.recipient }} · {{ AGENT_BUS_COPY.deliveryState[receipt.state] }}
                  </li>
                </ul>
              </li>
            </ol>
            <GcButton v-for="row in selected.filter(item => item.delivery?.state === 'held')" :key="row.message.id"
              size="row" :disabled="bus.pending" @click="releaseHeld(row)">{{ AGENT_BUS_COPY.releaseHeld }}</GcButton>
            <form class="mt-gc-12" @submit.prevent="reply">
              <GcFormField class="block text-gc-12" :label="AGENT_BUS_COPY.reply">
                <GcTextarea v-model="draft" class="block w-full" :placeholder="AGENT_BUS_COPY.replyPlaceholder" :disabled="bus.pending" />
              </GcFormField>
              <GcButton type="submit" variant="primary" :disabled="bus.pending || draft.trim().length === 0">
                {{ bus.pending ? AGENT_BUS_COPY.sending : AGENT_BUS_COPY.send }}
              </GcButton>
            </form>
          </template>
        </section>
      </div>
    </template>
  </GcSurface>
</template>
