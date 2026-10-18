import { describe, expect, it } from 'vitest'
import { parse } from 'vue/compiler-sfc'
import * as ts from 'typescript'

const sources = {
  ...import.meta.glob<string>('/src/components/**/*.vue', { query: '?raw', import: 'default', eager: true }),
  ...import.meta.glob<string>('/src/composables/**/*.ts', { query: '?raw', import: 'default', eager: true }),
}
const migratedSources = {
  ...import.meta.glob<string>('/src/stores/issueIntakeRequests.ts', { query: '?raw', import: 'default', eager: true }),
  ...import.meta.glob<string>('/src/stores/reviewRepositoryGrantRecoveries.ts', { query: '?raw', import: 'default', eager: true }),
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
const migratedConsumers = new Map([
  ['reportReviewRepositoryGrantRecoveries.ts', '/src/stores/reviewRepositoryGrantRecoveries.ts'],
  ['useIssueIntakeRequests.ts', '/src/stores/issueIntakeRequests.ts'],
])
const PUBLISHER = /\b(?:[A-Za-z_$][\w$]*|use[A-Za-z_$][\w$]*Store\(\))\.(?:publish|report)[A-Z]\w*\s*\(|\b(?:toasts?|useToastStore\(\))\.show\s*\(|\buse(?:Messages|BackgroundTasks)Store\(\)\.(?:add|recordFailure|warn)\s*\(|\b(?:messages|tasks)\.(?:add|recordFailure|warn)\s*\(|\b(?:backgroundTasks|background)\.(?:warn|recordFailure)\s*\(|\b(?:[A-Za-z_$][\w$]*|useBackgroundTasksStore\(\))\.observeNotices\s*\(/g
const STATUS_TASK = /\buse(?:Store|Background)StatusTask\s*\(\s*\{(.*?)\}\s*\)/gs
const STATUS_REQUEST = /\buseBackgroundStatusRequest\s*\(/g
const STATUS_FAILURE = /\b(?:failure|status)\s*:/
const PUBLICATION_DISABLED = /\bpublishMessage\s*:\s*false\b/
const BACKGROUND_RECEIVERS = new Set(['backgroundTasks', 'background', 'tasks'])
const BACKGROUND_HANDLE = 'backgroundTask'

function backgroundPublicationSites(source: string): string[] {
  const file = ts.createSourceFile('publication.ts', source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TS)
  const sites: string[] = []
  function visit(node: ts.Node): void {
    if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression)) {
      const receiver = node.expression.expression
      const isBackgroundStore = (ts.isIdentifier(receiver) && BACKGROUND_RECEIVERS.has(receiver.text))
        || (ts.isCallExpression(receiver) && ts.isIdentifier(receiver.expression)
          && receiver.expression.text === 'useBackgroundTasksStore')
      if (isBackgroundStore && node.expression.name.text === 'fail'
        && node.arguments[3]?.kind !== ts.SyntaxKind.FalseKeyword) sites.push(node.expression.getText(file))
      if (ts.isIdentifier(receiver) && receiver.text === BACKGROUND_HANDLE
        && node.expression.name.text === 'fail'
        && node.arguments[4]?.kind !== ts.SyntaxKind.FalseKeyword) sites.push(node.expression.getText(file))
      if (isBackgroundStore && node.expression.name.text === 'track') {
        const tracking = node.arguments[2]
        const publicationDisabled = tracking !== undefined && ts.isObjectLiteralExpression(tracking)
          && tracking.properties.some(property => ts.isPropertyAssignment(property)
            && property.name.getText(file) === 'publishMessage'
            && property.initializer.kind === ts.SyntaxKind.FalseKeyword)
        if (!publicationDisabled) sites.push(node.expression.getText(file))
      }
    }
    ts.forEachChild(node, visit)
  }
  visit(file)
  return sites
}

function publicationSites(source: string): string[] {
  const sites = [...source.matchAll(PUBLISHER)].map(match => match[0])
  sites.push(...[...source.matchAll(STATUS_REQUEST)].map(match => match[0]))
  sites.push(...backgroundPublicationSites(source))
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
      'useBackgroundStatusRequest({ kind: kind, request: () => load() })',
      'useMessagesStore().add({ text: message })',
      'backgroundTasks.warn({ text: message })',
      'background.recordFailure(error)',
      'backgroundTasks.fail(task, message, null)',
      'tasks.fail(task, message, retry)',
      'useBackgroundTasksStore().fail(task, message, null)',
      'backgroundTask.fail(task, message, retry)',
      'backgroundTasks.track(start, run)',
      'tasks.track(start, run)',
      'useBackgroundTasksStore().track(start, run)',
      'toasts.show({ text: message })',
      'store.publishFailure(error)',
    ]
    expect(examples.length).toBeGreaterThan(0)
    for (const example of examples) expect(publicationSites(example), example).toHaveLength(1)
    const disabled = 'useStoreStatusTask({ active: () => loading, failure: () => error, publishMessage: false })'
    expect(publicationSites(disabled)).toEqual([])
    expect(publicationSites('backgroundTasks.fail(task, message, { run: () => retry() }, false)')).toEqual([])
    expect(publicationSites('backgroundTask.fail(task, message, retry, code, false)')).toEqual([])
    expect(publicationSites('backgroundTasks.track(start, run, { publishMessage: false })')).toEqual([])
  })

  it('keeps ticketed consumers free of message and progress publication', () => {
    const files = Object.entries(sources).filter(([path]) =>
      !path.includes('/__tests__/') && ticketFiles.has(path.slice(path.lastIndexOf('/') + 1)))
    const names = new Set(files.map(([path]) => path.slice(path.lastIndexOf('/') + 1)))
    const activeConsumers = new Set([...ticketFiles].filter(name => !migratedConsumers.has(name)))
    expect(names).toEqual(activeConsumers)
    expect(files).toHaveLength(activeConsumers.size)
    expect(new Set(Object.keys(migratedSources))).toEqual(new Set(migratedConsumers.values()))
    const sites = files.flatMap(([path, source]) => scripts(path, source)
      .flatMap(script => publicationSites(script).map(site => `${path}:${site}`)))
    expect(sites).toEqual([])
  })
})
