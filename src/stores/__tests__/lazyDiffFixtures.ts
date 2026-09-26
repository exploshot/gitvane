import type { Mock } from 'vitest'
import type { DiffFile, DiffFileSummary, IpcError, Result } from '@/types/generated/bindings'

export function summaries(files: readonly DiffFile[]): DiffFileSummary[] {
  return files.map(({ oldPath, newPath, status }) => ({ oldPath, newPath, status, identity: `content:${newPath ?? oldPath}` }))
}

export function installLazyFileResponses(list: Mock, file: Mock): void {
  file.mockImplementation(async (repoPath: string, target: unknown, path: string) => {
    const index = list.mock.calls.map((args, index) => ({ args, index })).reverse()
      .find(({ args }) => args[0] === repoPath && JSON.stringify(args[1]) === JSON.stringify(target))?.index
    if (index === undefined) throw new Error(`Missing summary fixture for ${path}`)
    const result = await list.mock.results[index]!.value as Result<DiffFile[], IpcError>
    if (result.status === 'error') return result
    const selected = result.data.find(entry => (entry.newPath ?? entry.oldPath) === path)
    if (selected === undefined) throw new Error(`Missing body fixture for ${path}`)
    return { status: 'ok', data: selected }
  })
}
