const IDENTIFIER = /^[A-Za-z_][A-Za-z_0-9]*$/
const VARIANT = /^[A-Z][A-Za-z0-9]*$/
const CLOSERS: Record<string, string> = { '(': ')', '[': ']', '{': '}' }

export type RustToken = string | { open: string; children: RustToken[] }
export type RustCommandPath = { module: string[]; name: string }

function required<T>(value: T | undefined, label: string): T {
  if (value === undefined) throw new Error(`Missing ${label}`)
  return value
}

export function rustTokens(source: string): RustToken[] {
  let offset = 0
  function parse(close?: string): RustToken[] {
    const tokens: RustToken[] = []
    while (offset < source.length) {
      const rest = source.slice(offset)
      const whitespace = /^\s+/.exec(rest)
      if (whitespace) { offset += required(whitespace[0], 'Rust whitespace').length; continue }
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
        if (depth !== 0) throw new Error('Unterminated Rust comment')
        continue
      }
      const raw = /^r(#+)?"/.exec(rest)
      if (raw) {
        const opener = required(raw[0], 'Rust raw string opener')
        const hashes = raw[1] ?? ''
        const terminator = `"${hashes}`
        const end = source.indexOf(terminator, offset + opener.length)
        if (end < 0) throw new Error('Unterminated Rust raw string')
        tokens.push(source.slice(offset, end + terminator.length))
        offset = end + terminator.length
        continue
      }
      const literal = /^(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])')/s.exec(rest)
      if (literal) {
        const value = required(literal[0], 'Rust literal')
        tokens.push(value)
        offset += value.length
        continue
      }
      const character = required(source[offset], 'Rust character')
      if (character === close) { offset++; return tokens }
      if (Object.values(CLOSERS).includes(character)) throw new Error(`Unexpected ${character}`)
      if (Object.hasOwn(CLOSERS, character)) {
        offset++
        tokens.push({ open: character, children: parse(required(CLOSERS[character], `closer for ${character}`)) })
        continue
      }
      const atom = /^(?:'[A-Za-z_][A-Za-z_0-9]*|[A-Za-z_][A-Za-z_0-9]*|::|->|.)/s.exec(rest)
      const token = required(atom?.[0], 'Rust token')
      tokens.push(token)
      offset += token.length
    }
    if (close) throw new Error(`Unclosed ${close}`)
    return tokens
  }
  return parse()
}

function splitCommaSeparated(tokens: RustToken[]): RustToken[][] {
  const parts: RustToken[][] = []
  let current: RustToken[] = []
  for (const token of tokens) {
    if (token === ',') {
      if (current.length === 0) throw new Error('Empty Rust item')
      parts.push(current)
      current = []
    } else current.push(token)
  }
  if (current.length > 0) parts.push(current)
  return parts
}

export function rustEnumVariants(source: string, enumName: string): string[] {
  if (!IDENTIFIER.test(enumName)) throw new Error(`Invalid Rust enum name ${enumName}`)
  const tokens = rustTokens(source)
  const declarations: RustToken[][] = []
  tokens.forEach((token, index) => {
    if (token !== 'enum' || tokens[index + 1] !== enumName) return
    const body = tokens[index + 2]
    if (typeof body !== 'object' || body.open !== '{') throw new Error(`Malformed Rust enum ${enumName}`)
    declarations.push(body.children)
  })
  if (declarations.length !== 1) throw new Error(`Expected exactly one Rust enum ${enumName}, found ${declarations.length}`)
  const variants = splitCommaSeparated(required(declarations[0], `Rust enum ${enumName} body`)).map((item) => {
    let index = 0
    while (item[index] === '#') {
      const attribute = item[index + 1]
      if (typeof attribute !== 'object' || attribute.open !== '[') throw new Error(`Malformed Rust enum ${enumName} attribute`)
      index += 2
    }
    const name = item[index]
    if (typeof name !== 'string' || !VARIANT.test(name)) throw new Error(`Unreadable Rust enum ${enumName} variant`)
    const payload = item[index + 1]
    if (payload !== undefined && (typeof payload !== 'object' || (payload.open !== '{' && payload.open !== '('))) {
      throw new Error(`Unsupported Rust enum ${enumName} variant ${name}`)
    }
    if (item.length !== index + (payload === undefined ? 1 : 2)) throw new Error(`Unsupported Rust enum ${enumName} variant ${name}`)
    return name
  })
  if (variants.length === 0) throw new Error(`Rust enum ${enumName} has no variants`)
  return variants
}

export function camelCasedRustEnumVariants(source: string, enumName: string): string[] {
  return rustEnumVariants(source, enumName).map((variant) => variant.charAt(0).toLowerCase() + variant.slice(1))
}

export function registeredCommandPaths(source: string): RustCommandPath[] {
  const invocations: RustToken[][] = []
  function visit(tokens: RustToken[]) {
    tokens.forEach((token, index) => {
      if (token === 'collect_commands' && tokens[index + 1] === '!') {
        const argument = tokens[index + 2]
        if (typeof argument !== 'object' || argument.open !== '[') throw new Error('Missing collect_commands! arguments')
        invocations.push(argument.children)
      }
      if (typeof token === 'object') visit(token.children)
    })
  }
  visit(rustTokens(source))
  if (invocations.length !== 1) throw new Error(`expected exactly one collect_commands! invocation, found ${invocations.length}`)
  const paths = splitCommaSeparated(required(invocations[0], 'collect_commands! arguments')).map((path) => {
    path.forEach((token, index) => {
      if (typeof token !== 'string' || (index % 2 === 0 ? !IDENTIFIER.test(token) : token !== '::')) {
        throw new Error(`Unsupported command path ${JSON.stringify(path)}`)
      }
    })
    if (path.length % 2 !== 1) throw new Error('Incomplete command path')
    const identifiers = path.filter((_, index) => index % 2 === 0).map(String)
    return { module: identifiers.slice(0, -1), name: required(identifiers[identifiers.length - 1], 'command name') }
  })
  if (paths.length === 0) throw new Error('collect_commands! has no commands')
  return paths
}

export function registeredCommandNames(source: string): string[] {
  return registeredCommandPaths(source).map(({ name }) => name)
}
