import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { JIRA_COPY as copy } from '@/constants/jira'
import { useMessagesStore } from '@/stores/messages'
import type { JiraTransition } from '@/types/generated/bindings'

type JiraAction = 'transition' | 'comment' | 'link'
type JiraActionResult<T> = { kind: 'ok'; data: T } | { kind: 'error'; message: string } | { kind: 'stale' }

export const useJiraIssueActionsStore = defineStore('jiraIssueActions', () => {
  function report(connectionId: string, issueId: string, message: string, detail?: string): JiraActionResult<never> {
    useMessagesStore().add({ key: `jira:${connectionId}:${issueId}`, severity: 'error',
      source: copy.actions, text: message, detail })
    return { kind: 'error', message }
  }

  async function loadTransitions(repoPath: string, connectionId: string, issueId: string,
    isCurrent: () => boolean): Promise<JiraActionResult<JiraTransition[]>> {
    try {
      const result = await commands.getJiraTransitions(repoPath, connectionId, issueId)
      if (!isCurrent()) return { kind: 'stale' }
      if (result.status === 'error') return report(connectionId, issueId, copy.transitionFailed, result.error.message)
      return { kind: 'ok', data: result.data }
    } catch (error) {
      return isCurrent() ? report(connectionId, issueId, copy.transitionFailed, String(error)) : { kind: 'stale' }
    }
  }

  async function write(action: JiraAction, repoPath: string, connectionId: string, issueId: string,
    transitionId: string, commentBody: string, pullRequestUrl: string, pullRequestTitle: string,
    isCurrent: () => boolean): Promise<JiraActionResult<null>> {
    if (action === 'transition' && !transitionId
      || action === 'comment' && !commentBody
      || action === 'link' && (!pullRequestUrl || !pullRequestTitle)) {
      return report(connectionId, issueId, copy.required)
    }
    try {
      const result = action === 'transition'
        ? await commands.transitionJiraIssue(repoPath, connectionId, issueId, transitionId)
        : action === 'comment'
          ? await commands.commentOnJiraIssue(repoPath, connectionId, issueId, commentBody)
          : await commands.linkJiraPullRequest(repoPath, connectionId, issueId, pullRequestUrl, pullRequestTitle)
      if (!isCurrent()) return { kind: 'stale' }
      if (result.status === 'error') return report(connectionId, issueId, copy.writeFailed, result.error.message)
      useMessagesStore().add({ key: `jira:${connectionId}:${issueId}:updated`, severity: 'info',
        source: copy.actions, text: copy.updated })
      return { kind: 'ok', data: null }
    } catch (error) {
      return isCurrent() ? report(connectionId, issueId, copy.writeFailed, String(error)) : { kind: 'stale' }
    }
  }

  return { loadTransitions, write }
})
