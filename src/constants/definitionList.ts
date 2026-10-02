export interface DefinitionEntry {
  id: string
  label: string
  value: string
  monospace?: boolean
}

export interface DefinitionSection {
  id: string
  heading: string
  entries: readonly DefinitionEntry[]
}
