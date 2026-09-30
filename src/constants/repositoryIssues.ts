export const REPOSITORY_ISSUES_COPY = {
  navigation: 'Issues', title: 'Repository issues', loading: 'Loading repository issues…',
  empty: 'No open issues in this repository.', continue: 'More provider results may contain issues. Continue to the next page.',
  refresh: 'Refresh', next: 'Next', previous: 'Previous',
  open: 'Open in provider', openFailed: 'Could not open the issue in your browser.',
  loadFailed: 'Could not load repository issues.',
  noRepository: 'Open a repository to see its issues.',
  noRemote: 'This checkout has no remote repository.',
  unrecognizedRemotes: 'No recognized GitHub or GitLab remote was found.',
  unconnectedHost: 'Connect the GitHub or GitLab account for this repository to see its issues.',
  unconnectedAccount: 'Connect the account for this repository to see its issues.',
  unverifiedCandidate: 'The remote repository could not be confirmed. Refresh provider repositories and try again.',
  connect: 'Connect account', ambiguous: 'More than one provider repository matches this checkout.',
} as const
