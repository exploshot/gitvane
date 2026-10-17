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
)
SCRIPT = re.compile(r'<script\b[^>]*>(.*?)</script>', re.S)


class PublicationOwnership(unittest.TestCase):
    def test_ticketed_consumers_do_not_publish(self):
        files = [path for directory in ('components', 'composables')
                 for path in (ROOT / 'src' / directory).rglob('*')
                 if path.name in TICKET_FILES and '__tests__' not in path.parts]
        self.assertGreaterEqual(len(files), 24)
        sites = []
        for path in files:
            contents = path.read_text()
            source = SCRIPT.search(contents).group(1) if path.suffix == '.vue' else contents
            sites.extend(f'{path.relative_to(ROOT)}:{match.group()}'
                         for match in PUBLISHER.finditer(source))
        self.assertEqual(sites, [])
