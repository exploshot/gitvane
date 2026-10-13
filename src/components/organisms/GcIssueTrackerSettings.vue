<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { computed, ref, watch } from 'vue'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { ISSUE_TRACKER_COPY as copy, ISSUE_TRACKER_LIMITS as limits } from '@/constants/issueTracker'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useMessagesStore } from '@/stores/messages'
import type { TrackerConnection } from '@/types/generated/bindings'
const tracker = useIssueTrackerStore()
const messages = useMessagesStore()
useBackgroundStatusTask({ kind: 'component-progress', active: () => tracker.loading || tracker.pending,
  repoPath: () => tracker.repoPath, subject: () => copy.loading, failure: () => tracker.error })
watch(() => tracker.error, error => {
  if (error) messages.add({ key: 'issue-tracker:error', severity: 'error', source: copy.title, text: error })
})
watch(() => tracker.recovery, recovery => {
  if (recovery) messages.add({ key: `issue-tracker:partial:${recovery.connection.connectionId}`,
    severity: 'warning', source: copy.title, text: copy.partial,
    detail: recovery.metadataError?.message ?? recovery.cleanupError?.message })
})
const selectedId = ref('')
const label = ref('')
const baseUrl = ref('')
const source = ref<'youTrack' | 'jira'>('youTrack')
const email = ref('')
const token = ref('')
const prefixDrafts = ref<Record<string, string>>({})
const savedPrefixDrafts = ref<Record<string, string>>({})
const existing = computed(() => tracker.connections.find(connection => connection.connectionId === selectedId.value))
function edit(connection: TrackerConnection | undefined): void {
  selectedId.value = connection?.connectionId ?? ''; label.value = connection?.label ?? ''
  baseUrl.value = connection?.baseUrl ?? ''; source.value = connection?.source ?? 'youTrack'
  email.value = ''; token.value = ''
}
watch(() => tracker.repoPath, () => {
  email.value = ''
  token.value = ''
  prefixDrafts.value = {}
  savedPrefixDrafts.value = {}
})
function synchronizePrefixDrafts(): void {
  const saved = Object.fromEntries(tracker.connections.map(connection => [connection.connectionId,
    tracker.bindings.find(binding => binding.connectionId === connection.connectionId)?.prefixes.join(', ') ?? '']))
  prefixDrafts.value = Object.fromEntries(tracker.connections.map(connection => {
    const connectionId = connection.connectionId
    const draft = prefixDrafts.value[connectionId]
    const previous = savedPrefixDrafts.value[connectionId]
    return [connectionId, draft !== undefined && previous !== undefined && draft !== previous
      ? draft
      : saved[connectionId] ?? '']
  }))
  savedPrefixDrafts.value = saved
}
watch(() => [tracker.bindings, tracker.connections, tracker.loading], () => {
  if (!tracker.loading) synchronizePrefixDrafts()
}, { immediate: true })
async function connect(): Promise<void> {
  const secret = token.value
  token.value = ''
  if (!label.value.trim() || !baseUrl.value.trim() || !secret.trim()) {
    messages.add({ key: 'issue-tracker:validation', severity: 'error', source: copy.title, text: copy.required }); return
  }
  if (source.value === 'jira' && !email.value.trim()) {
    messages.add({ key: 'issue-tracker:email', severity: 'error', source: copy.title, text: copy.emailRequired }); return
  }
  const connection = { connectionId: selectedId.value || crypto.randomUUID(), label: label.value.trim(), baseUrl: baseUrl.value.trim(), source: source.value }
  await tracker.connect(connection, secret, email.value.trim())
  if (tracker.recovery?.connection.connectionId === connection.connectionId) edit(tracker.recovery.connection)
}
function prefixes(connectionId: string): void {
  const text = prefixDrafts.value[connectionId]
  if (text === undefined) return
  const keys = text.split(',').map(prefix => prefix.trim())
  if (keys.some(prefix => !prefix) || new Set(keys).size !== keys.length) {
    messages.add({ key: 'issue-tracker:prefixes', severity: 'error', source: copy.title, text: copy.invalidPrefixes }); return
  }
  void tracker.savePrefixes(connectionId, keys)
}
</script>
<template>
  <section class="issue-settings" :aria-label="copy.title" :aria-busy="tracker.loading || tracker.pending">
    <h3>{{ copy.title }}</h3>

    
    <GcButton v-if="tracker.error" :disabled="tracker.pending" @click="tracker.load">{{ copy.retry }}</GcButton>
    <div v-if="tracker.recovery"><GcButton :disabled="tracker.pending" @click="tracker.disconnect(tracker.recovery.connection)">{{ copy.cleanup }}</GcButton><GcButton :disabled="tracker.pending" @click="edit(tracker.recovery.connection)">{{ copy.retry }}</GcButton></div>
    <form @submit.prevent="connect">
      <GcSelect :value="selectedId" :disabled="tracker.pending" :label="copy.title" @update:model-value="edit(tracker.connections.find(connection => connection.connectionId === $event))">
        <option value="">{{ copy.add }}</option><option v-for="connection in tracker.connections" :key="connection.connectionId" :value="connection.connectionId">{{ connection.label }}</option>
      </GcSelect>
      <GcFormField required :label="copy.label"><GcTextInput v-model="label" :maxlength="limits.label" :disabled="tracker.pending" autocomplete="off" required /></GcFormField>
      <GcSelect :value="source" :disabled="tracker.pending || !!existing" :label="copy.source" @update:model-value="source = $event as 'youTrack' | 'jira'">
        <option value="youTrack">{{ copy.youTrack }}</option><option value="jira">{{ copy.jira }}</option>
      </GcSelect>
      <GcFormField required :label="copy.url"><GcTextInput v-model="baseUrl" type="url" :maxlength="limits.url" :readonly="!!existing || tracker.recovery?.connection.connectionId === selectedId" :disabled="tracker.pending" autocomplete="off" required /></GcFormField>
      <GcFormField v-if="source === 'jira'" required :label="copy.email"><GcTextInput v-model="email" type="email" :disabled="tracker.pending" autocomplete="username" required /></GcFormField>
      <GcFormField required :label="copy.token"><GcTextInput v-model="token" type="password" :disabled="tracker.pending" autocomplete="new-password" required /></GcFormField>
      <GcButton type="submit" :disabled="tracker.pending || tracker.loading">{{ existing ? copy.update : copy.save }}</GcButton>
    </form>
    <article v-for="connection in tracker.connections" :key="connection.connectionId">
      <header><strong>{{ connection.label }}</strong><GcButton :disabled="tracker.pending" @click="tracker.disconnect(connection)">{{ copy.disconnect }}</GcButton></header>
      <p>{{ connection.source === 'jira' ? copy.jira : copy.youTrack }} · {{ connection.baseUrl }}</p>
      <template v-if="tracker.repoPath">
        <GcFormField :label="copy.prefixes"><GcTextInput v-model="prefixDrafts[connection.connectionId]" :disabled="tracker.pending || tracker.loading" :label="`${connection.label} ${copy.prefixes}`" /></GcFormField>
        <small>{{ copy.prefixHint }}</small>
        <div class="actions"><GcButton :disabled="tracker.pending || tracker.loading" @click="prefixes(connection.connectionId)">{{ copy.bind }}</GcButton><GcButton :disabled="tracker.pending || tracker.loading" @click="tracker.removePrefixes(connection.connectionId)">{{ copy.unbind }}</GcButton></div>
      </template>
      <p v-else>{{ copy.noRepository }}</p>
    </article>
  </section>
</template>
<style scoped>
.issue-settings { display: grid; gap: 16px; max-width: 620px; }
form, article { display: grid; gap: 10px; padding: 14px; border: 1px solid var(--gc-bd); border-radius: 8px; }
label { display: grid; gap: 5px; font-size: 12px; }
input, select { padding: 7px; color: var(--gc-tx); background: var(--gc-bg); border: 1px solid var(--gc-bd); border-radius: 4px; }
header, .actions { display: flex; justify-content: space-between; gap: 8px; }
button { padding: 6px 10px; border-radius: 4px; background: var(--gc-acbg); color: var(--gc-ac2); }
button:disabled { opacity: .5; } p, small { overflow-wrap: anywhere; color: var(--gc-tx2); }
.loading { min-height: 30px; background: var(--gc-elev); }
</style>
