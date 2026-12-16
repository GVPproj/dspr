import { satteri } from '@astrojs/markdown-satteri';
import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import starlightLinksValidator from 'starlight-links-validator';

const base = '/dspr';

// Astro prefixes generated navigation, but not URLs authored in Markdown.
function projectLink(node) {
  if (node.url.startsWith('/') && !node.url.startsWith('//')) {
    return { ...node, url: base + node.url };
  }
}

export default defineConfig({
  site: 'https://gvpproj.github.io',
  base,
  markdown: {
    processor: satteri({
      mdastPlugins: [{
        name: 'project-links',
        link: projectLink,
        image: projectLink,
        definition: projectLink,
      }],
    }),
  },
  integrations: [
    starlight({
      title: 'dspr',
      pagefind: false,
      plugins: [starlightLinksValidator()],
      sidebar: [
        'index',
        'build',
        { label: 'Guides', items: [{ autogenerate: { directory: 'guides' } }] },
        'integration',
        { label: 'CLI reference', items: [{ autogenerate: { directory: 'reference' } }] },
      ],
    }),
  ],
});
