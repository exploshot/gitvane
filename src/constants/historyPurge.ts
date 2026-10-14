export const HISTORY_PURGE_COPY = {
  title: 'Remove from history',
  action: 'Remove from history…',
  paths: 'Paths to remove',
  sizeAudit: 'Find large files in history',
  sizeAuditTitle: 'Largest history blobs',
  sizeAuditEmpty: 'No blobs were found in reachable history.',
  sizeAuditUnavailable: 'History size audit is unavailable for this repository.',
  sizeAuditEstimate: (bytes: number) => `Listed unique blobs could recover up to ${bytes.toLocaleString()} bytes before compression and retained references.`,
  sizeAuditRow: (bytes: number, atHead: boolean, retainedAtHead: boolean) =>
    `${bytes.toLocaleString()} bytes · ${atHead ? 'at HEAD' : retainedAtHead ? 'retained at HEAD under another path' : 'history only'}`,
  sizeAuditFirst: 'First commit',
  sizeAuditLast: 'Last commit',
  sizeAuditApply: 'Add selected paths',
  auditedPaths: 'Selected exact paths',
  removeAuditedPath: 'Remove exact path',
  pathHelp: 'Enter one repository-relative path per line. Globs such as **/.env and *.pem match paths throughout history.',
  refs: 'References',
  allRefs: 'All local branches, tags, stash and notes',
  selectedRefs: 'Selected references',
  refHelp: 'Enter one full ref name per line. Remote-tracking refs require an explicit name.',
  secrets: 'Literal secrets to redact',
  secretHelp: 'Enter one literal string per line. Matching bytes in retained files become ***REMOVED***.',
  keepEmpty: 'Keep commits that become empty',
  addToGitignore: 'Add exact paths to the root .gitignore in this worktree',
  preview: 'Preview changes',
  review: 'Review',
  confirm: 'Confirm',
  result: 'Result',
  back: 'Back',
  cancel: 'Cancel',
  continue: 'Continue',
  run: 'Remove from history',
  working: 'Working…',
  runningInBackground: 'This purge is running in Background jobs.',
  processing: (completed: number, total: number | null) => total === null
    ? `Commits processed: ${completed}` : `Commits processed: ${completed} / ${total}`,
  cancelling: 'Cancellation requested. The purge will stop before references change if it is still safe to cancel.',
  repoName: 'Type the repository name to confirm',
  confirmHint: (name: string) => `Type ${name} to confirm this history rewrite.`,
  noPaths: 'Enter at least one path or literal secret.',
  noRefs: 'Enter at least one reference.',
  scanned: 'Commits scanned',
  rewritten: 'Commits rewritten',
  dropped: 'Commits dropped',
  removed: 'Blobs removed',
  redacted: 'Blobs redacted',
  signatures: 'Signatures removed',
  affectedRefs: 'Affected references',
  remotes: 'Remote branches that need a force push',
  noRemotes: 'No affected remote-tracking branches.',
  backup: 'Backup references remain available until finalization. Purged blobs are still recoverable.',
  rotation: 'Rotate any leaked secret. Removing local history does not revoke it. Other clones, forks, provider caches and pull request refs may retain the old objects.',
  providerGuidance: 'Provider guidance on cached pull request refs',
  providerGuidanceUrl: 'https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/removing-sensitive-data-from-a-repository',
  lfs: 'Git LFS storage is not removed by this operation.',
  purgeId: 'Purge ID',
  previous: 'Previous purges',
  loadPrevious: 'Load previous purges',
  undo: 'Undo',
  finalize: 'Finalize',
  finalizeWarning: 'Finalizing deletes the backup references and prunes the old objects. This cannot be undone.',
  finalizeConfirm: 'I understand finalization cannot be undone',
  forcePush: 'Force-push affected branches',
  forcePushConfirm: 'Confirm this remote branch push',
  forcePushGuidance: 'Use a force push with the expected remote commit to protect changes made by others.',
  failed: 'History purge failed.',
  invalid: 'The history purge response was invalid.',
  refreshed: 'History was changed, but the repository view could not refresh.',
} as const

export const HISTORY_PURGE_STEPS = ['paths', 'preview', 'confirm', 'result'] as const
export const HISTORY_SIZE_SCHEMA_VERSION = 2
export const HISTORY_SIZE_RESULT_LIMIT = 20
export const HISTORY_SIZE_PATH_LIMIT = 4_096
export const HISTORY_SIZE_OID_HEX_LENGTH = 40
export const HISTORY_SIZE_SNAPSHOT_HEX_LENGTH = 64
export const HISTORY_SIZE_CONTROL_MAX_CODE = 31
export const HISTORY_SIZE_DELETE_CODE = 127
export const HISTORY_SIZE_UNAVAILABLE_REASONS = ['repository', 'head', 'path', 'scanLimit', 'changed', 'remoteSession'] as const
export type HistoryPurgeStep = typeof HISTORY_PURGE_STEPS[number]
export const HISTORY_PURGE_JOB_PREFIX = 'history-purge:'
export const HISTORY_PURGE_MESSAGE_KIND = {
  preview: 'preview',
  purge: 'purge',
  refresh: 'refresh',
  undo: 'undo',
  finalize: 'finalize-failure',
  list: 'list',
} as const
export const HISTORY_SIZE_JOB_PREFIX = 'history-size:'
export const HISTORY_PURGE_POLL_INTERVAL_MS = 250
