import js from '@eslint/js'
import pluginVue from 'eslint-plugin-vue'
import tseslint from 'typescript-eslint'

export default [
  js.configs.recommended,
  ...tseslint.configs.recommended,
  ...pluginVue.configs['flat/recommended'],
  {
    files: ['**/*.cjs'],
    languageOptions: { sourceType: 'commonjs' },
  },
  {
    files: ['tools/tauri-wdio/**/*.mjs'],
    languageOptions: {
      globals: {
        process: 'readonly',
        browser: 'readonly',
        describe: 'readonly',
        it: 'readonly',
        before: 'readonly',
        after: 'readonly',
        beforeEach: 'readonly',
        afterEach: 'readonly',
        document: 'readonly',
        window: 'readonly',
        Element: 'readonly',
        Event: 'readonly',
        DragEvent: 'readonly',
        DataTransfer: 'readonly',
      },
    },
  },
  {
    files: ['**/*.vue'],
    languageOptions: {
      parserOptions: {
        parser: tseslint.parser,
      },
    },
  },
  {
    rules: {
      '@typescript-eslint/no-unused-vars': ['error', {
        argsIgnorePattern: '^_',
        varsIgnorePattern: '^_',
        caughtErrorsIgnorePattern: '^_',
      }],
    },
  },
  {
    ignores: [
      '.claude/**',
      'dist/**',
      'docs/**',
      'node_modules/**',
      'vendor/**',
      'src/types/generated/**',
      'src-tauri/**',
      'ci/**',
      'crates/**',
      'tools/agent-queue/web/**',
    ],
  },
]
