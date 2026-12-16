import assert from 'node:assert/strict';
import { existsSync, globSync, readFileSync } from 'node:fs';

// Include image and script sources, which the Markdown link validator misses.
const base = '/dspr/';
for (const page of globSync('dist/**/*.html')) {
  const html = readFileSync(page, 'utf8');
  for (const [, url] of html.matchAll(/\b(?:href|src)="(\/(?!\/)[^"]*)"/g)) {
    const { pathname } = new URL(url, 'https://gvpproj.github.io');
    assert(pathname.startsWith(base), `${page}: outside Pages base: ${url}`);
    const file = pathname.slice(base.length) + (pathname.endsWith('/') ? 'index.html' : '');
    assert(existsSync(`dist/${file}`), `${page}: missing Pages file: ${url}`);
  }
}

const sitemap = readFileSync('dist/sitemap-0.xml', 'utf8');
assert(sitemap.includes('<loc>https://gvpproj.github.io/dspr/</loc>'), 'Missing Pages homepage');
