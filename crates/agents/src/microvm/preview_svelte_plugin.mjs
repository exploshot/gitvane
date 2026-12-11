export default function gitvaneSveltePreview() {
  return {
    name: 'gitvane-svelte-preview',
    apply: 'serve',
    transformIndexHtml() {
      return [{ tag: 'script', attrs: { type: 'module', src: '/gitvane-preview-adapter/svelte-adapter.js' }, injectTo: 'head' }]
    },
  }
}
