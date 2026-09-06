<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import GcSettingsCheckbox from '@/components/atoms/GcSettingsCheckbox.vue'
import { useCommitIdentity } from '@/composables/useCommitIdentity'
import { useRepositoryCommands } from '@/composables/useRepositoryCommands'
import { REPOSITORY_COMMAND_COPY as copy } from '@/constants/repositoryCommands'
import { useRepositoryStore } from '@/stores/repository'

const props = withDefaults(defineProps<{ active?: boolean }>(), { active: true })
const emit = defineEmits<{ committed: [] }>()
const repository = useRepositoryStore()
const actions = useRepositoryCommands()
const { pending, busy, error, notice, stagedCount } = actions
const identity = useCommitIdentity()
const { name, email, editing, loading: identityLoading, missing, error: identityError } = identity
const summary = ref('')
const description = ref('')
const amend = ref(false)
const optionsOpen = ref(false)
const summaryInput = ref<HTMLInputElement | null>(null)
const message = computed(() => description.value.trim()
  ? `${summary.value.trim()}\n\n${description.value.trim()}` : summary.value.trim())

watch(() => [props.active, repository.repoPath, repository.activeTabId, repository.activeTabEpoch, repository.loadGeneration] as const,
  (current, previous) => {
    if (previous && current.every((value, index) => value === previous[index])) return
    if (previous && current.slice(1).some((value, index) => value !== previous[index + 1])) {
      summary.value = ''; description.value = ''; amend.value = false
    }
    optionsOpen.value = false
    if (props.active) void identity.load()
    else identity.reset()
  }, { immediate: true, flush: 'sync' })
watch(editing, value => { if (value) optionsOpen.value = true }, { flush: 'sync' })
function toggleOptions(event: Event): void {
  if (event.target instanceof HTMLDetailsElement) optionsOpen.value = event.target.open
}
async function commit(): Promise<void> {
  if (!props.active || identityLoading.value || !summary.value.trim()) return
  if (await actions.commit(message.value, name.value, email.value, amend.value)) {
    summary.value = ''; description.value = ''; amend.value = false
    optionsOpen.value = false
    void identity.load()
    emit('committed')
  }
}
function focus(): void { summaryInput.value?.focus() }
defineExpose({ focus })
</script>

<template>
  <form class="commit-composer" :aria-label="copy.commit" @submit.prevent="commit">
    <p>{{ stagedCount }} {{ copy.staged }}</p>
    <p v-if="stagedCount === 0">{{ copy.noStaged }}</p>
    <p v-if="error" role="alert" class="command-error">{{ error }}</p>
    <p v-if="notice" role="status">{{ notice }}</p>
    <label>{{ copy.summary }}<input ref="summaryInput" v-model="summary" data-ui="commit.summary" required :disabled="pending || !active"></label>
    <label>{{ copy.description }}<textarea v-model="description" data-ui="commit.description" rows="3" :disabled="pending || !active" /></label>
    <label class="checkbox"><GcSettingsCheckbox v-model="amend" data-ui="commit.amend" :label="copy.amend" :disabled="pending || !active || !repository.status?.headSha" />{{ copy.amend }}</label>
    <p v-if="amend">{{ copy.amendWarning }}</p>
    <p v-if="identityLoading" role="status">{{ copy.loadingIdentity }}</p>
    <p v-else-if="!editing && name && email" data-ui="commit.identity">{{ copy.identity(name, email) }}</p>
    <details :open="optionsOpen" @toggle="toggleOptions">
      <summary>{{ copy.commitOptions }}</summary>
      <p v-if="missing">{{ copy.identityMissing }}</p>
      <p v-if="identityError" role="alert" class="command-error">{{ copy.identityFailed }} {{ identityError }}</p>
      <button v-if="!editing" type="button" data-ui="commit.editIdentity" :disabled="pending || identityLoading || !active" @click="editing = true">{{ copy.editIdentity }}</button>
      <div v-else class="author-fields">
        <label>{{ copy.authorName }}<input v-model="name" data-ui="commit.authorName" required :disabled="pending || identityLoading || !active"></label>
        <label>{{ copy.authorEmail }}<input v-model="email" data-ui="commit.authorEmail" type="email" required :disabled="pending || identityLoading || !active"></label>
      </div>
      <p>{{ copy.authorHint }}</p>
    </details>
    <button class="command-submit" data-ui="commit.submit" type="submit" :disabled="!active || busy || identityLoading || stagedCount === 0 || !summary.trim() || !name.trim() || !email.trim()">{{ amend ? copy.amend : copy.commit }}</button>
  </form>
</template>

<style scoped>
.commit-composer { display: flex; flex-direction: column; gap: var(--gc-size-8); padding: var(--gc-size-12); color: var(--gc-tx); }
label { display: flex; flex-direction: column; gap: var(--gc-size-4); min-width: 0; }
input, textarea { width: 100%; min-width: 0; padding: var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-bg); color: var(--gc-tx); }
textarea { resize: vertical; }
.author-fields { display: grid; grid-template-columns: minmax(0,1fr) minmax(0,1fr); gap: var(--gc-size-8); }
.checkbox { flex-direction: row; align-items: center; }
.checkbox input { width: auto; }
p { color: var(--gc-tx2); overflow-wrap: anywhere; font-size: var(--gc-size-11); }
.command-error { color: var(--gc-red); }
button, summary { cursor: pointer; }
button { padding: var(--gc-size-6) var(--gc-size-8); border-radius: var(--gc-size-4); font-size: var(--gc-size-12); }
button:disabled { opacity: .5; cursor: default; }
button:focus-visible, input:focus-visible, textarea:focus-visible, summary:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.command-submit { position: sticky; bottom: 0; align-self: stretch; border: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-elev); }
</style>
