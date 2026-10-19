import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { JIRA_COPY as copy } from '@/constants/jira'
import { useMessagesStore } from '@/stores/messages'
import type { JiraTransition } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode, isNonFailureOperation } from '@/utils/ipcError'

type JiraAction = 'load' | 'transition' | 'comment' | 'link'
type JiraActionResult<T> = { kind: 'ok'; data: T } | { kind: 'error'; message: string } | { kind: 'stale' }

export const useJiraIssueActionsStore = defineStore('jiraIssueActions', () => {
  function key(action: JiraAction, repoPath: string, connectionId: string, issueId: string): string {
    return `jira:${repoPath}:${connectionId}:${issueId}:${action}`
  }
  function report(action: JiraAction, repoPath: string, connectionId: string, issueId: string,
    message: string, reason?: unknown): JiraActionResult<never> {
    if (isNonFailureOperation(reason)) return { kind: 'stale' }
    useMessagesStore().add({ key: key(action, repoPath, connectionId, issueId), severity: 'error',
      failure: { kind: 'issues', code: ipcErrorCode(reason), repository: repoPath, provider: connectionId },
      source: copy.actions, text: message,
      detail: reason instanceof Error ? String(reason) : errorMessage(reason, null) ?? undefined }, { toast: false })
    return { kind: 'error', message }
  }

  async function loadTransitions(repoPath: string, connectionId: string, issueId: string,
    isCurrent: () => boolean): Promise<JiraActionResult<JiraTransition[]>> {
    try {
      const result = await commands.getJiraTransitions(repoPath, connectionId, issueId)
      if (!isCurrent()) return { kind: 'stale' }
      if (result.status === 'error') return report('load', repoPath, connectionId, issueId, copy.transitionFailed, result.error)
      useMessagesStore().dismissKey(key('load', repoPath, connectionId, issueId))
      return { kind: 'ok', data: result.data }
    } catch (error) {
      return isCurrent() ? report('load', repoPath, connectionId, issueId, copy.transitionFailed, error) : { kind: 'stale' }
    }
  }

  async function write(action: JiraAction, repoPath: string, connectionId: string, issueId: string,
    transitionId: string, commentBody: string, pullRequestUrl: string, pullRequestTitle: string,
    isCurrent: () => boolean): Promise<JiraActionResult<null>> {
    if (action === 'transition' && !transitionId
      || action === 'comment' && !commentBody
      || action === 'link' && (!pullRequestUrl || !pullRequestTitle)) {
      return report(action, repoPath, connectionId, issueId, copy.required)
    }
    try {
      const result = action === 'transition'
        ? await commands.transitionJiraIssue(repoPath, connectionId, issueId, transitionId)
        : action === 'comment'
          ? await commands.commentOnJiraIssue(repoPath, connectionId, issueId, commentBody)
          : await commands.linkJiraPullRequest(repoPath, connectionId, issueId, pullRequestUrl, pullRequestTitle)
      if (!isCurrent()) return { kind: 'stale' }
      if (result.status === 'error') return report(action, repoPath, connectionId, issueId, copy.writeFailed, result.error)
      useMessagesStore().dismissKey(key(action, repoPath, connectionId, issueId))
      useMessagesStore().add({ key: `jira:${connectionId}:${issueId}:updated`, severity: 'info',
        source: copy.actions, text: copy.updated })
      return { kind: 'ok', data: null }
    } catch (error) {
      return isCurrent() ? report(action, repoPath, connectionId, issueId, copy.writeFailed, error) : { kind: 'stale' }
    }
  }

  return { loadTransitions, write }
})
