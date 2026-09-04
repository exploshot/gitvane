import type { BranchRef, CommitNode, IpcError, RepositoryStatus } from '../src/types/generated/bindings'

const QA_MODE = 'qa'
const DEFAULT_PATH = '/qa/gitvane'
const HEAD_SHA = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
const ROOT_SHA = 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'
const MAIN_BRANCH = 'main'
const NO_FIXTURE = 'NGG-62: no fixture for command'
const FORCED_FAILURE = 'NGG-62: forced failure for command'
const signature = {
  name: 'QA Author',
  email: 'qa@example.invalid',
  timestamp: 1788512400,
  offsetMinutes: 0,
}
const commits: CommitNode[] = [
  { sha: HEAD_SHA, parents: [ROOT_SHA], author: signature, committer: signature,
    summary: 'Add browser QA harness', body: null },
  { sha: ROOT_SHA, parents: [], author: signature, committer: signature,
    summary: 'Initialize repository', body: null },
]
const branches: BranchRef[] = [
  { name: MAIN_BRANCH, fullName: 'refs/heads/main', kind: 'localBranch',
    targetSha: HEAD_SHA, isHead: true, upstream: 'origin/main', ahead: 1, behind: 0 },
  { name: 'origin/main', fullName: 'refs/remotes/origin/main', kind: 'remoteBranch',
    targetSha: ROOT_SHA, isHead: false, upstream: null, ahead: 0, behind: 0 },
]
const status: RepositoryStatus = {
  head: MAIN_BRANCH,
  headSha: HEAD_SHA,
  detached: false,
  entries: [{ path: 'qa/README.md', origPath: null,
    indexStatus: 'unmodified', worktreeStatus: 'modified' }],
}

type InvokeArgs = Record<string, unknown> | undefined
type Callback = (value: unknown) => void
const log: { command: string; args: InvokeArgs }[] = []
const failures = new Map<string, IpcError>()
const callbacks = new Map<number, Callback>()
let callbackId = 0

const control = {
  log,
  dialogPath: DEFAULT_PATH as string | null,
  fail(command: string) {
    failures.set(command, { code: 'ipc', message: `${FORCED_FAILURE}: ${command}` })
  },
  reset() {
    log.length = 0
    failures.clear()
    control.dialogPath = DEFAULT_PATH
  },
}

const fixtures: Record<string, () => unknown> = {
  get_commit_graph: () => commits,
  list_branches: () => branches,
  get_repository_status: () => status,
  'plugin:dialog|open': () => control.dialogPath,
}

const internals = {
  async invoke(command: string, args?: Record<string, unknown>) {
    log.push({ command, args: structuredClone(args) })
    const failure = failures.get(command)
    if (failure) throw structuredClone(failure)
    if (!Object.hasOwn(fixtures, command)) {
      throw { code: 'ipc', message: `${NO_FIXTURE}: ${command}` } satisfies IpcError
    }
    return structuredClone(fixtures[command]())
  },
  transformCallback(callback: Callback, once = false) {
    const id = ++callbackId
    callbacks.set(id, (value) => {
      if (once) callbacks.delete(id)
      callback(value)
    })
    return id
  },
  unregisterCallback(id: number) {
    callbacks.delete(id)
  },
  runCallback(id: number, value: unknown) {
    const callback = callbacks.get(id)
    if (!callback) throw new Error(`NGG-62: unknown callback ${id}`)
    callback(value)
  },
  metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
}

declare global {
  interface Window {
    __NGG_QA__: typeof control
  }
}

if (import.meta.env.DEV && import.meta.env.MODE === QA_MODE) {
  if ('__TAURI_INTERNALS__' in window) {
    throw new Error('NGG-62: refusing to replace an existing Tauri runtime')
  }
  Object.defineProperty(window, '__TAURI_INTERNALS__', { value: internals })
  window.__NGG_QA__ = control
}
