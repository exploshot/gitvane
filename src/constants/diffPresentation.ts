export const DIFF_PRESENTATION_LIMITS = {
  lineCodeUnits: 4096,
  wordTokens: 256,
  syntaxTokens: 256,
  replacementLinesPerSide: 32,
} as const

export const DIFF_WRAP_INDENT_MAX_CHARS = 24

export const UTF16_SINGLE_CODE_UNIT_MAXIMUM = 0xffff

export type DiffSyntaxKind = 'keyword' | 'string' | 'number' | 'comment'
export type DiffSyntaxLanguage = 'javascript' | 'rust' | 'json' | 'config'

export const DIFF_SYNTAX_EXTENSIONS: Readonly<Record<string, DiffSyntaxLanguage>> = {
  ts: 'javascript', mts: 'javascript', cts: 'javascript',
  js: 'javascript', mjs: 'javascript', cjs: 'javascript',
  rs: 'rust', json: 'json', toml: 'config', yaml: 'config', yml: 'config',
}

export const DIFF_SYNTAX_KEYWORDS: Readonly<Record<DiffSyntaxLanguage, ReadonlySet<string>>> = {
  javascript: new Set('as async await break case catch class const continue debugger default delete do else enum export extends false finally for from function if implements import in instanceof interface let new null of private protected public readonly return satisfies static super switch this throw true try type typeof undefined var void while yield'.split(' ')),
  rust: new Set('as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type union unsafe use where while'.split(' ')),
  json: new Set('true false null'.split(' ')),
  config: new Set('true false null'.split(' ')),
}
