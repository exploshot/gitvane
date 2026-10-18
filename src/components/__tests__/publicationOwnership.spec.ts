import { describe, expect, it } from 'vitest'
import { parse } from 'vue/compiler-sfc'

const sources = {
  ...import.meta.glob<string>('/src/components/**/*.vue', { query: '?raw', import: 'default', eager: true }),
  ...import.meta.glob<string>('/src/composables/**/*.ts', { query: '?raw', import: 'default', eager: true }),
}
const ticketFiles = new Set([
  'GcCiInsights.vue', 'GcCouplingWarnings.vue', 'GcDashboardConnections.vue',
  'GcDependencyDiffInsights.vue', 'GcIssueHoverWorkspace.vue', 'GcJiraIssueActions.vue',
  'GcLocalReview.vue', 'GcPrFinishReviewModal.vue', 'GcPreviewComparisonPanel.vue',
  'GcPreviewPanel.vue', 'GcPullRequestList.vue', 'GcRepositoryPullRequestsPanel.vue',
  'GcReviewAnalysisPanel.vue', 'GcReviewDetailPane.vue', 'GcReviewWorkspaceView.vue',
  'GcSavedPrViewEditor.vue', 'reportReviewRepositoryGrantRecoveries.ts',
  'repositoryProviderLink.ts', 'useDependencyPopover.ts', 'useIssueIntake.ts',
  'useIssueIntakeRequests.ts', 'useOwnershipGaps.ts', 'usePullRequestFactRefresh.ts',
  'useReviewLineComments.ts', 'useReviewPaneLayout.ts', 'useStartPullRequest.ts',
])
const MIN_TICKET_CONSUMERS = 24
const PUBLISHER = /\b(?:[A-Za-z_$][\w$]*|use[A-Za-z_$][\w$]*Store\(\))\.(?:publish|report)[A-Z]\w*\s*\(|\b(?:toasts?|useToastStore\(\))\.show\s*\(|\buse(?:Messages|BackgroundTasks)Store\(\)\.(?:add|fail|recordFailure|warn)\s*\(|\b(?:messages|tasks)\.(?:add|fail|recordFailure|warn)\s*\(|\b(?:backgroundTasks|background)\.(?:warn|recordFailure)\s*\(|\b(?:[A-Za-z_$][\w$]*|useBackgroundTasksStore\(\))\.observeNotices\s*\(/g
const STATUS_TASK = /\buse(?:Store|Background)StatusTask\s*\(\s*\{(.*?)\}\s*\)/gs
const STATUS_FAILURE = /\b(?:failure|status)\s*:/
const PUBLICATION_DISABLED = /\bpublishMessage\s*:\s*false\b/

function publicationSites(source: string): string[] {
  const sites = [...source.matchAll(PUBLISHER)].map(match => match[0])
  sites.push(...[...source.matchAll(STATUS_TASK)]
    .filter(match => STATUS_FAILURE.test(match[1] ?? '') && !PUBLICATION_DISABLED.test(match[1] ?? ''))
    .map(match => match[0].split('(')[0] ?? ''))
  return sites
}

function scripts(path: string, source: string): string[] {
  if (path.endsWith('.ts')) return [source]
  const parsed = parse(source, { filename: path })
  expect(parsed.errors, path).toEqual([])
  const blocks = [parsed.descriptor.script?.content, parsed.descriptor.scriptSetup?.content]
    .filter((content): content is string => content !== undefined)
  expect(blocks.length, path).toBeGreaterThan(0)
  return blocks
}

describe('NGG-1947 publication ownership', () => {
  it('detects direct and indirect publication routes', () => {
    const examples = [
      'tasks.observeNotices(() => state, value => value)',
      'useBackgroundTasksStore().observeNotices(() => state, value => value)',
      'useStoreStatusTask({ active: () => loading, failure: () => error })',
      'useBackgroundStatusTask({ active: () => loading, status: () => state })',
      'useMessagesStore().add({ text: message })',
      'backgroundTasks.warn({ text: message })',
      'background.recordFailure(error)',
      'toasts.show({ text: message })',
      'store.publishFailure(error)',
    ]
    expect(examples.length).toBeGreaterThan(0)
    for (const example of examples) expect(publicationSites(example), example).toHaveLength(1)
    const disabled = 'useStoreStatusTask({ active: () => loading, failure: () => error, publishMessage: false })'
    expect(publicationSites(disabled)).toEqual([])
  })

  it('keeps ticketed consumers free of message and progress publication', () => {
    const files = Object.entries(sources).filter(([path]) =>
      !path.includes('/__tests__/') && ticketFiles.has(path.slice(path.lastIndexOf('/') + 1)))
    const names = new Set(files.map(([path]) => path.slice(path.lastIndexOf('/') + 1)))
    expect(names.size).toBeGreaterThanOrEqual(MIN_TICKET_CONSUMERS)
    expect(files.length).toBeGreaterThanOrEqual(MIN_TICKET_CONSUMERS)
    const sites = files.flatMap(([path, source]) => scripts(path, source)
      .flatMap(script => publicationSites(script).map(site => `${path}:${site}`)))
    expect(sites).toEqual([])
  })
})
