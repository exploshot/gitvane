const IDENTIFIER = /^[A-Za-z_][A-Za-z_0-9]*$/
const CLOSERS: Record<string, string> = { '(': ')', '[': ']', '{': '}' }

type Token = string | { open: string; children: Token[] }

function rustTokens(source: string): Token[] {
  let offset = 0
  function parse(close?: string): Token[] {
    const tokens: Token[] = []
    while (offset < source.length) {
      const rest = source.slice(offset)
      const whitespace = /^\s+/.exec(rest)
      if (whitespace) { offset += whitespace[0].length; continue }
      if (rest.startsWith('//')) {
        const end = source.indexOf('\n', offset)
        offset = end < 0 ? source.length : end
        continue
      }
      if (rest.startsWith('/*')) {
        let depth = 1
        offset += '/*'.length
        while (depth > 0 && offset < source.length) {
          if (source.startsWith('/*', offset)) { depth++; offset += '/*'.length }
          else if (source.startsWith('*/', offset)) { depth--; offset += '*/'.length }
          else offset++
        }
        if (depth !== 0) throw new Error('NGG-62: unterminated Rust comment')
        continue
      }
      const literal = /^(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])')/s.exec(rest)
      if (literal) { tokens.push(literal[0]); offset += literal[0].length; continue }
      const character = source[offset]
      if (character === close) { offset++; return tokens }
      if (Object.values(CLOSERS).includes(character)) throw new Error(`NGG-62: unexpected ${character}`)
      if (Object.hasOwn(CLOSERS, character)) {
        offset++
        tokens.push({ open: character, children: parse(CLOSERS[character]) })
        continue
      }
      const atom = /^(?:::|->|.)/s.exec(rest) ?? /^[A-Za-z_][A-Za-z_0-9]*/.exec(rest)
      const token = atom?.[0]
      if (token === undefined) throw new Error('NGG-62: unreadable Rust token')
      tokens.push(token)
      offset += token.length
    }
    if (close) throw new Error(`NGG-62: unclosed ${close}`)
    return tokens
  }
  return parse()
}

function splitArguments(tokens: Token[]): Token[][] {
  const parts: Token[][] = []
  let current: Token[] = []
  for (const token of tokens) {
    if (token === ',') {
      if (!current.length) throw new Error('NGG-62: empty collect_commands! argument')
      parts.push(current)
      current = []
    } else current.push(token)
  }
  if (current.length) parts.push(current)
  return parts
}

export function registeredCommandNames(source: string): string[] {
  const invocations: Token[][] = []
  function visit(tokens: Token[]) {
    tokens.forEach((token, index) => {
      if (token === 'collect_commands' && tokens[index + 1] === '!') {
        const argument = tokens[index + 2]
        if (typeof argument !== 'object') throw new Error('NGG-62: missing collect_commands! arguments')
        invocations.push(argument.children)
      }
      if (typeof token === 'object') visit(token.children)
    })
  }
  visit(rustTokens(source))
  if (invocations.length !== 1) {
    throw new Error(`NGG-62: expected exactly one collect_commands! invocation, found ${invocations.length}`)
  }
  return splitArguments(invocations[0]).map((path) => {
    path.forEach((token, index) => {
      if (typeof token !== 'string' || (index % 2 === 0 ? !IDENTIFIER.test(token) : token !== '::')) {
        throw new Error(`NGG-62: unsupported command path ${JSON.stringify(path)}`)
      }
    })
    if (path.length % 2 !== 1) throw new Error('NGG-62: incomplete command path')
    const identifiers = path.filter((_, index) => index % 2 === 0).map(String)
    const name = identifiers[identifiers.length - 1]
    if (name === undefined) throw new Error('NGG-62: command path missing a name')
    return name
  })
}
