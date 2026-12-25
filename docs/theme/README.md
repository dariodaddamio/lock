# Theme of the documentation

A plugin for Astro Starlight: all pages on the left, the text in the middle, the sections of the page on the right, a search over the whole text, and diagrams made of plain HTML. This site uses it, and another site can use it too.

## Use it in another site

The folder is a package. A site in another repository installs it from a commit of this one, so nothing is copied and nothing changes until the site moves to another commit:

```sh
pnpm add "docs-theme@github:dariodaddamio/lock#<commit>&path:/docs/theme"
```

```js
import docsTheme, { movedPages } from 'docs-theme';

export default defineConfig({
  integrations: [
    starlight({
      title: 'My site',
      plugins: [docsTheme()],
      tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 2 },
      sidebar: [{ label: 'Overview', link: '/' }],
    }),
    movedPages({ '/old/': { to: '/new/', sections: { 'old-heading': '/new/#heading' } } }),
  ],
});
```

It lives here because this repository is public, so a build needs no access token, and because the site next to it shows at once when a change breaks something. npm cannot install a folder of a repository. pnpm can.

## Write a page

- The `description` of a page is its first sentence, in larger type below the title.
- ` ```sh title="Install" ` gives a code block a caption. Every block gets a copy button.
- A table scrolls sideways when it does not fit. On a phone, one with four columns or more shows each row as a block, unless it holds numbers. The first cell is bold there, except for text with the class `plain`. A table with an empty heading row is shown without it.

```mdx
import Flow from 'docs-theme/Flow.astro';

<Flow
  label="What the diagram shows, for screen readers"
  steps={[
    { title: 'Request', text: 'The first box.' },
    { title: 'Check', time: '40 ms', exit: { title: 'Refused', text: 'Where it can end.' } },
    { title: 'Done', main: true },
  ]}
/>
```

`pair: [box, box]` in place of `title` shows two boxes that act at the same time.

## Check a site

The tools need Playwright. Run them after `astro build`.

| Command | What it does |
| --- | --- |
| `node theme/tools/check.mjs dist old-addresses.json <word>` | Follows every internal link and old address, measures the contrast of all text in both themes, looks for text outside the window at 1440, 768 and 390 px and with text at 200 percent, and walks menu, outline and search with the keyboard. `<word>` is one that the search has to find. |
| `node theme/tools/shots.mjs dist <folder> <long page> <word>` | Takes pictures in three widths and both themes. |
| `node theme/tools/serve.mjs dist` | Shows the built site on this computer. |

## Other people's work

Inter is under the SIL Open Font License, see `fonts/OFL.txt`. The icons are from Lucide, under the ISC licence.
