<script setup lang="ts">
import { ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { JIRA_COPY as copy } from '@/constants/jira'
import { useJiraIssueActionsStore } from '@/stores/jiraIssueActions'
import type { JiraTransition } from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string; connectionId: string; issueId: string }>()
const emit = defineEmits<{ updated: [] }>()
const actions = useJiraIssueActionsStore()
const transitions = ref<JiraTransition[]>([])
const transitionId = ref('')
const commentBody = ref('')
const pullRequestUrl = ref('')
const pullRequestTitle = ref('')
const busy = ref(false)
const failure = ref<string | null>(null)
let selectionVersion = 0
useStoreStatusTask({ kind: 'issues', repoPath: () => props.repoPath,
  subject: () => `${copy.actions}: ${props.issueId}`, active: () => busy.value, failure: () => failure.value,
  publishMessage: false })
watch(() => [props.repoPath, props.connectionId, props.issueId], () => {
  selectionVersion += 1
  busy.value = false; failure.value = null
  transitions.value = []; transitionId.value = ''; commentBody.value = ''
  pullRequestUrl.value = ''; pullRequestTitle.value = ''
})
async function loadTransitions(): Promise<void> {
  if (busy.value) return
  const version = selectionVersion
  const repoPath = props.repoPath
  const connectionId = props.connectionId
  const issueId = props.issueId
  failure.value = null; busy.value = true
  const result = await actions.loadTransitions(repoPath, connectionId, issueId, () => version === selectionVersion)
  if (version !== selectionVersion) return
  if (result.kind === 'error') failure.value = result.message
  if (result.kind === 'ok') {
    transitions.value = result.data
    transitionId.value = result.data[0]?.id ?? ''
  }
  busy.value = false
}
async function write(action: 'transition' | 'comment' | 'link'): Promise<void> {
  if (busy.value) return
  const version = selectionVersion
  const repoPath = props.repoPath
  const connectionId = props.connectionId
  const issueId = props.issueId
  const selectedTransitionId = transitionId.value
  const submittedComment = commentBody.value.trim()
  const submittedUrl = pullRequestUrl.value.trim()
  const submittedTitle = pullRequestTitle.value.trim()
  failure.value = null; busy.value = true
  const result = await actions.write(action, repoPath, connectionId, issueId,
    selectedTransitionId, submittedComment, submittedUrl, submittedTitle, () => version === selectionVersion)
  if (version !== selectionVersion) return
  if (result.kind === 'error') failure.value = result.message
  if (result.kind === 'ok') {
    commentBody.value = ''; pullRequestUrl.value = ''; pullRequestTitle.value = ''
    emit('updated')
  }
  busy.value = false
}
</script>

<template>
  <section class="jira-actions" :aria-label="copy.actions">
    <h3>{{ copy.actions }}</h3>
    <GcButton :disabled="busy" @click="loadTransitions">{{ copy.loadTransitions }}</GcButton>
    <div v-if="transitions.length" class="jira-action-row">
      <GcSelect v-model="transitionId" :label="copy.transition" :disabled="busy">
        <option v-for="transition in transitions" :key="transition.id" :value="transition.id">{{ transition.name }}</option>
      </GcSelect>
      <GcButton :disabled="busy || !transitionId" @click="write('transition')">{{ copy.transition }}</GcButton>
    </div>
    <GcFormField :label="copy.commentBody"><GcTextarea v-model="commentBody" :disabled="busy" /></GcFormField>
    <GcButton :disabled="busy || !commentBody.trim()" @click="write('comment')">{{ copy.comment }}</GcButton>
    <GcFormField :label="copy.pullRequestUrl"><GcTextInput v-model="pullRequestUrl" type="url" :disabled="busy" /></GcFormField>
    <GcFormField :label="copy.pullRequestTitle"><GcTextInput v-model="pullRequestTitle" :disabled="busy" /></GcFormField>
    <GcButton :disabled="busy || !pullRequestUrl.trim() || !pullRequestTitle.trim()" @click="write('link')">{{ copy.link }}</GcButton>
  </section>
</template>

<style scoped>
.jira-actions { display: grid; gap: var(--gc-size-8); }
.jira-action-row { display: flex; align-items: end; gap: var(--gc-size-8); }
</style>
