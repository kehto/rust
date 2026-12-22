import { defineConfig } from 'vitepress'
import { navigation } from './navigation.mjs'

const base = '/rust/'

export default defineConfig({
  base,
  outDir: '../site',
  title: 'Kehto Rust',
  description: 'Build a Nostr applet host in Rust. Verify publications, grant capabilities and mount a sandbox in your own webview.',
  cleanUrls: false,
  lastUpdated: true,
  // Rustdoc is copied in after VitePress. scripts/check-docs.mjs verifies these targets.
  ignoreDeadLinks: [/^\/?(?:rust\/)?api\//],
  markdown: {
    config(md) {
      // Rustdoc serves its own HTML. Let the browser load these links directly
      // so the VitePress client router never looks for a Markdown component.
      const renderLink = md.renderer.rules.link_open
      md.renderer.rules.link_open = (tokens, index, ...args) => {
        const link = tokens[index]
        const href = link.attrGet('href')
        if (href.startsWith('/api/')) {
          link.attrSet('target', '_self')
          link.attrSet('href', base + href.slice(1))
        }
        return renderLink(tokens, index, ...args)
      }
    },
  },
  head: [['meta', { name: 'theme-color', content: '#105647' }]],
  themeConfig: {
    nav: [
      { text: 'Start', link: '/' },
      { text: 'Tutorials', link: '/tutorials/' },
      { text: 'How-tos', link: '/how-tos/' },
      { text: 'Packages', link: '/packages/' },
      { text: 'API', link: '/reference/api' },
    ],
    sidebar: navigation,
    outline: { level: [2, 3], label: 'On this page' },
    search: { provider: 'local' },
    socialLinks: [{ icon: 'github', link: 'https://github.com/kehto/rust' }],
    editLink: {
      pattern: 'https://github.com/kehto/rust/edit/main/docs/:path',
      text: 'Edit this page on GitHub',
    },
    footer: { message: 'Kehto Rust · MIT license' },
  },
})
