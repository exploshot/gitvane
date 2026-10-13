import { defineStore } from 'pinia'
import { ref } from 'vue'

export interface IssueFlowDraft {
  repositoryPath: string
  title: string
  brief: string
}

export const useIssueFlowDraftStore = defineStore('issueFlowDraft', () => {
  const draft = ref<IssueFlowDraft | null>(null)
  function prepare(next: IssueFlowDraft): void { draft.value = next }
  function take(repositoryPath: string): IssueFlowDraft | null {
    if (draft.value?.repositoryPath !== repositoryPath) return null
    const value = draft.value
    draft.value = null
    return value
  }
  return { draft, prepare, take }
})
