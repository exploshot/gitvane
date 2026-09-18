const UNIT_VARIANT = /^[A-Z][A-Za-z0-9]*$/

function enumBody(source: string, enumName: string): string {
  const declaration = new RegExp(`\\benum\\s+${enumName}\\s*\\{`).exec(source)
  if (declaration === null) throw new Error(`NGG-410: enum ${enumName} was not declared`)
  const start = declaration.index + declaration[0].length
  let depth = 1
  for (let offset = start; offset < source.length; offset++) {
    const character = source[offset]
    if (character === '{') depth++
    if (character === '}') {
      depth--
      if (depth === 0) return source.slice(start, offset)
    }
  }
  throw new Error(`NGG-410: enum ${enumName} is unterminated`)
}

function camelCased(variant: string): string {
  return variant.charAt(0).toLowerCase() + variant.slice(1)
}

export function camelCasedRustEnumVariants(source: string, enumName: string): string[] {
  return enumBody(source, enumName)
    .split('\n')
    .map((line) => line.replace(/\/\/.*$/, '').trim().replace(/,$/, ''))
    .filter((line) => line.length > 0)
    .map((line) => {
      if (!UNIT_VARIANT.test(line)) throw new Error(`NGG-410: ${enumName} declares an unreadable variant ${JSON.stringify(line)}`)
      return camelCased(line)
    })
}
