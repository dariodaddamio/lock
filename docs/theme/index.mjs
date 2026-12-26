import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const overrides = [
  'ContentPanel',
  'Footer',
  'Header',
  'MarkdownContent',
  'PageFrame',
  'PageSidebar',
  'PageTitle',
  'Pagination',
  'Search',
  'Sidebar',
  'SkipLink',
  'ThemeProvider',
  'TwoColumnContent',
];

/** Turns ```sh title="Install" into a figure with a caption. The copy button is added in the browser. */
const codeTitle = {
  name: 'docs-theme:code-title',
  root(root) {
    const title = this.options.meta?.__raw?.match(/title="([^"]+)"/)?.[1];
    if (!title) return;
    const pre = root.children[0];
    pre.properties['aria-label'] = title;
    root.children = [
      {
        type: 'element',
        tagName: 'figure',
        properties: { class: 'code' },
        children: [
          {
            type: 'element',
            tagName: 'figcaption',
            properties: {},
            children: [{ type: 'text', value: title }],
          },
          pre,
        ],
      },
    ];
  },
};

/** Gives added, removed, passed and failed lines of plain output their colour. */
const outputLines = {
  name: 'docs-theme:output-lines',
  line(node) {
    if (this.options.lang !== 'text') return;
    const text = node.children.map((part) => part.children?.[0]?.value ?? '').join('');
    if (/^\s*\+ |^PASS\b/.test(text)) this.addClassToHast(node, 'added');
    if (/^\s*- |^FAIL\b/.test(text)) this.addClassToHast(node, 'removed');
  },
};

const escape = (text) => text.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;');

/**
 * Keeps old addresses working on a host that only serves files.
 * `moved` maps an old page to `{ to, sections }`. `sections` maps an old heading id to its new address.
 * A page that still exists gets the section map only, so leave `to` out for it.
 */
export function movedPages(moved) {
  return {
    name: 'docs-theme:moved',
    hooks: {
      'astro:build:done': ({ dir }) => {
        for (const [page, { to, sections = {} }] of Object.entries(moved)) {
          const map = JSON.stringify(sections).replaceAll('<', '\\u003c');
          const file = join(fileURLToPath(dir), page, 'index.html');
          if (!to) {
            const script = `<script>(m=>{const go=()=>{const t=m[location.hash.slice(1)];if(t)location.replace(t)};go();addEventListener('hashchange',go)})(${map})</script>`;
            writeFileSync(file, readFileSync(file, 'utf8').replace('</head>', () => `${script}</head>`));
            continue;
          }
          const address = escape(to);
          mkdirSync(dirname(file), { recursive: true });
          writeFileSync(
            file,
            `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>This page has moved</title><script>location.replace((${map})[location.hash.slice(1)]||${JSON.stringify(to)})</script><meta http-equiv="refresh" content="0;url=${address}"><meta name="robots" content="noindex"><link rel="canonical" href="${address}"></head><body><p>This page has moved to <a href="${address}">${address}</a>.</p></body></html>\n`,
          );
        }
      },
    },
  };
}

/** A Starlight plugin: all pages on the left, the text, and the sections of the page on the right. */
export default function docsTheme() {
  return {
    name: 'docs-theme',
    hooks: {
      'config:setup'({ config, updateConfig, addIntegration }) {
        updateConfig({
          components: {
            ...Object.fromEntries(overrides.map((name) => [name, `docs-theme/components/${name}.astro`])),
            ...config.components,
          },
          customCss: ['docs-theme/theme.css', ...(config.customCss ?? [])],
          expressiveCode: false,
          markdown: { ...config.markdown, headingLinks: false },
        });
        addIntegration({
          name: 'docs-theme:code',
          hooks: {
            'astro:config:setup': ({ updateConfig: update }) =>
              update({
                markdown: {
                  // Quoted messages and options such as --base keep their characters.
                  smartypants: false,
                  shikiConfig: { theme: 'css-variables', transformers: [codeTitle, outputLines] },
                },
              }),
          },
        });
      },
    },
  };
}
