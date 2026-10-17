from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[3]
TICKET_FILES = {
    'GcCiInsights.vue', 'GcCouplingWarnings.vue', 'GcDashboardConnections.vue',
    'GcDependencyDiffInsights.vue', 'GcIssueHoverWorkspace.vue', 'GcJiraIssueActions.vue',
    'GcLocalReview.vue', 'GcPrFinishReviewModal.vue', 'GcPreviewComparisonPanel.vue',
    'GcPreviewPanel.vue', 'GcPullRequestList.vue', 'GcRepositoryPullRequestsPanel.vue',
    'GcReviewAnalysisPanel.vue', 'GcReviewDetailPane.vue', 'GcReviewWorkspaceView.vue',
    'GcSavedPrViewEditor.vue', 'reportReviewRepositoryGrantRecoveries.ts',
    'repositoryProviderLink.ts', 'useDependencyPopover.ts', 'useIssueIntake.ts',
    'useIssueIntakeRequests.ts', 'useOwnershipGaps.ts', 'usePullRequestFactRefresh.ts',
    'useReviewLineComments.ts', 'useReviewPaneLayout.ts', 'useStartPullRequest.ts',
}
PUBLISHER = re.compile(
    r'\b(?:[A-Za-z_$][\w$]*|use[A-Za-z_$][\w$]*Store\(\))\.(?:publish|report)[A-Z]\w*\s*\('
    r'|\b(?:toasts?|useToastStore\(\))\.show\s*\('
    r'|\buse(?:Messages|BackgroundTasks)Store\(\)\.(?:add|fail|recordFailure|warn)\s*\('
    r'|\b(?:messages|tasks)\.(?:add|fail|recordFailure|warn)\s*\('
    r'|\b(?:[A-Za-z_$][\w$]*|useBackgroundTasksStore\(\))\.observeNotices\s*\('
)
STATUS_TASK = re.compile(r'\buse(?:Store|Background)StatusTask\s*\(\s*\{(.*?)\}\s*\)', re.S)
STATUS_FAILURE = re.compile(r'\b(?:failure|status)\s*:')
PUBLICATION_DISABLED = re.compile(r'\bpublishMessage\s*:\s*false\b')
SCRIPT = re.compile(r'<script\b[^>]*>(.*?)</script>', re.S)


def publication_sites(source):
    sites = [match.group() for match in PUBLISHER.finditer(source)]
    sites.extend(match.group().split('(')[0] for match in STATUS_TASK.finditer(source)
                 if STATUS_FAILURE.search(match.group(1))
                 and not PUBLICATION_DISABLED.search(match.group(1)))
    return sites


class PublicationOwnership(unittest.TestCase):
    def test_indirect_publisher_detection(self):
        examples = [
            'tasks.observeNotices(() => state, value => value)',
            'useBackgroundTasksStore().observeNotices(() => state, value => value)',
            'useStoreStatusTask({ active: () => loading, failure: () => error })',
            'useBackgroundStatusTask({ active: () => loading, status: () => state })',
        ]
        self.assertGreater(len(examples), 0)
        for example in examples:
            self.assertEqual(len(publication_sites(example)), 1, example)
        disabled = 'useStoreStatusTask({ active: () => loading, failure: () => error, publishMessage: false })'
        self.assertEqual(publication_sites(disabled), [])

    def test_ticketed_consumers_do_not_publish(self):
        files = [path for directory in ('components', 'composables')
                 for path in (ROOT / 'src' / directory).rglob('*')
                 if path.name in TICKET_FILES and '__tests__' not in path.parts]
        self.assertGreaterEqual(len(files), 24)
        sites = []
        for path in files:
            contents = path.read_text()
            source = SCRIPT.search(contents).group(1) if path.suffix == '.vue' else contents
            sites.extend(f'{path.relative_to(ROOT)}:{site}' for site in publication_sites(source))
        self.assertEqual(sites, [])
