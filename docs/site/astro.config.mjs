import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import starlightLinksValidator from 'starlight-links-validator';

export default defineConfig({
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
