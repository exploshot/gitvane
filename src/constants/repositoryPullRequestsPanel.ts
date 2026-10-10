export type NotLinkedReason =
  | 'unavailable'
  | 'noRemote'
  | 'unrecognizedRemotes'
  | 'unconnectedHost'
  | 'unconnectedAccount'
  | 'unverifiedCandidate'

export const REPOSITORY_PULL_REQUESTS_PANEL_COPY = {
  heading: 'Pull requests',
  loading: 'Resolving this repository with a provider...',
  loadingRows: [1, 2, 3],
  notLinkedHeading: 'Not linked to a pull request provider',
  notLinkedReason: {
    unavailable: 'This repository is unavailable. Reopen it to see its pull requests.',
    noRemote: 'This checkout has no remotes to resolve a provider repository from.',
    unrecognizedRemotes: 'None of this checkout’s remotes point to a recognized provider host.',
    unconnectedHost: 'Connect a provider account for this repository host to see its pull requests.',
    unconnectedAccount: 'No connected account in this session matches the linked provider host.',
    // see NGG-347: a single candidate with no cached provider-repository row
    unverifiedCandidate: 'A matching provider repository could not be confirmed. Sync provider repositories, then reopen this panel.',
  } satisfies Record<NotLinkedReason, string>,
  ambiguousHeading: 'Multiple provider repositories match this checkout',
  ambiguousRepositoriesDetail: 'Candidate repositories: ',
  ambiguousListSeparator: ', ',
  unavailableHeading: 'Provider repository unavailable',
  repositoryUnavailableHeading: 'Repository unavailable',
  repositoryUnavailable: 'This repository is unavailable. Reopen it to see its pull requests.',
  remoteSessionUnavailableHeading: 'Remote session unavailable',
  remoteSessionUnavailable: 'Reconnect to the remote session to see this repository’s pull requests.',
  noRepository: 'Open a repository to see its pull requests.',
  revalidating: 'Checking provider repository availability...',
  errorHeading: 'Pull requests could not be loaded',
  staleRemoteUrl: (remote: string, current: string) =>
    `This repository moved on the provider from ${remote} to ${current}. Pull requests still load; update the git remote of this checkout to the new URL.`,
} as const
