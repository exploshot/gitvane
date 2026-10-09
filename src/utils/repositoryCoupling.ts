interface CouplingFilePaths {
  path: string | null
  previousPath: string | null
  renamed: boolean
}

export function couplingFilePaths(files: readonly CouplingFilePaths[]): string[] {
  const paths = new Set<string>()
  for (const file of files) {
    if (file.path !== null) paths.add(file.path)
    if (file.renamed && file.previousPath !== null) paths.add(file.previousPath)
  }
  return [...paths]
}
