import type { ProfilePeerUnknownCause, ProfileWriterState } from '@/types/generated/bindings'

export const PROFILE_WRITER_POLL_INTERVAL_MS = 15_000
export const PROFILE_WRITER_MESSAGE_KEY = 'profile-writer:state'
export const PROFILE_WRITER_REFRESH_FAILURE_KEY = 'profile-writer:refresh'
export const PROFILE_WRITER_REFRESH_FAILURE_KIND = 'profile-writer-refresh'

const UNKNOWN_CAUSE_COPY: Record<ProfilePeerUnknownCause, string> = {
  untrustedRuntime: 'the daemon runtime directory is not private',
  discoveryOverflow: 'too many daemon runtime directories were found',
  runtimeUnreadable: 'the daemon runtime directory is unreadable',
  socketUnreadable: 'the daemon socket is unreadable',
  probeTimedOut: 'the daemon socket did not answer in time',
}

export const PROFILE_WRITER_COPY = {
  source: 'Profile',
  badgeLabel: (state: ProfileWriterState): string => {
    if (state.kind === 'alone') return 'Sole writer'
    if (state.kind === 'daemonPeer') return 'Daemon shares profile'
    return 'Peer state unknown'
  },
  badgeTitle: (state: ProfileWriterState): string => {
    if (state.kind === 'alone') return 'This process is the only writer of the profile.'
    if (state.kind === 'daemonPeer') return 'A live daemon writes to the same profile.'
    return `Whether another process writes to the profile is unknown: ${UNKNOWN_CAUSE_COPY[state.cause]}.`
  },
  transition: (state: ProfileWriterState): string => {
    if (state.kind === 'alone') return 'The daemon left the profile; this process is the only writer.'
    if (state.kind === 'daemonPeer') return 'A live daemon now shares the profile with this process.'
    return `Profile peer state is unknown: ${UNKNOWN_CAUSE_COPY[state.cause]}.`
  },
  refreshFailed: 'Could not read the profile writer state.',
} as const
