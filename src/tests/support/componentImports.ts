import { posix } from 'node:path'
import ts from 'typescript'
import { expect } from 'vitest'
import { parse } from 'vue/compiler-sfc'

interface ComponentImport {
  readonly target: string
  readonly defaultName: string | null
}

interface SourceComponents {
  readonly imports: ComponentImport[]
  readonly templateAst: unknown | null
}

function resolveComponentImport(path: string, specifier: string): string | null {
  if (!specifier.endsWith('.vue')) return null
  if (specifier.startsWith('@/')) return `/src/${specifier.slice(2)}`
  if (specifier.startsWith('/src/')) return specifier
  if (specifier.startsWith('.')) return posix.resolve(posix.dirname(path), specifier)
  return null
}

export function sourceComponents(path: string, source: string): SourceComponents {
  const vue = path.endsWith('.vue') ? parse(source, { filename: path }) : null
  if (vue !== null) expect(vue.errors, path).toEqual([])
  const scripts = vue === null
    ? [source]
    : [vue.descriptor.script?.content, vue.descriptor.scriptSetup?.content]
        .filter((text): text is string => text !== undefined)
  const imports: ComponentImport[] = []
  for (const script of scripts) {
    const tree = ts.createSourceFile(path, script, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    function visit(node: ts.Node): void {
      if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node))
        && node.moduleSpecifier !== undefined && ts.isStringLiteral(node.moduleSpecifier)) {
        const target = resolveComponentImport(path, node.moduleSpecifier.text)
        if (target !== null) {
          imports.push({
            target,
            defaultName: ts.isImportDeclaration(node) ? node.importClause?.name?.text ?? null : null,
          })
        }
      }
      if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
        const argument = node.arguments[0]
        if (argument !== undefined && ts.isStringLiteral(argument)) {
          const target = resolveComponentImport(path, argument.text)
          if (target !== null) imports.push({ target, defaultName: null })
        }
      }
      ts.forEachChild(node, visit)
    }
    visit(tree)
  }
  return { imports, templateAst: vue?.descriptor.template?.ast ?? null }
}
