import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import docsTheme, { movedPages } from 'docs-theme';
import { moved } from './moved.mjs';

const repository = 'https://github.com/dariodaddamio/lock';

export default defineConfig({
  site: 'https://lock.dariodaddamio.com',
  base: '/',
  integrations: [
    starlight({
      title: 'lock',
      favicon: '/favicon.svg',
      plugins: [docsTheme()],
      description:
        "Freeze regions of a repository so coding agents cannot change them without a person's approval.",
      editLink: { baseUrl: `${repository}/edit/main/docs/` },
      tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 2 },
      sidebar: [
        { label: 'Overview', link: '/' },
        { label: 'Get started', link: '/get-started/' },
        { label: 'How it works', link: '/how-it-works/' },
        {
          label: 'Use',
          items: [
            { label: 'Lock and approve', link: '/using/' },
            { label: 'Team and CI', link: '/team/' },
          ],
        },
        {
          label: 'Reference',
          items: [
            { label: 'Commands', link: '/commands/' },
            { label: 'Limits', link: '/limits/' },
          ],
        },
        {
          label: 'Project',
          items: [
            { label: 'GitHub', link: repository },
            { label: 'Releases', link: `${repository}/releases` },
            { label: 'Changelog', link: `${repository}/blob/main/CHANGELOG.md` },
            { label: 'Contributing', link: `${repository}/blob/main/CONTRIBUTING.md` },
            { label: 'Security', link: `${repository}/blob/main/SECURITY.md` },
          ],
        },
      ],
    }),
    movedPages(moved),
  ],
});
