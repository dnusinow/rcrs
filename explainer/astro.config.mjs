import { readFileSync } from 'node:fs';
import mdx from '@astrojs/mdx';
import starlight from '@astrojs/starlight';
import { defineConfig } from 'astro/config';
import codeblocks, { linksValidatorExclude } from 'starlight-codeblocks';
import linksValidator from 'starlight-links-validator';

const grammarUrl = new URL('../editor/vscode/syntaxes/rcrs.tmLanguage.json', import.meta.url);
const site = new URL(process.env.EXPLAINER_SITE ?? 'http://localhost:4321');
const grammar = JSON.parse(readFileSync(grammarUrl, 'utf8'));

export default defineConfig({
  site: site.origin,
  base: site.pathname,
  trailingSlash: 'always',
  integrations: [
    starlight({
      title: 'rcrs internals',
      description: 'An illustrated guide to the Rust implementation of the rc shell.',
      customCss: ['./src/styles/field-guide.css'],
      components: { Head: './src/components/GuideHead.astro' },
      social: [{ icon: 'github', label: 'rcrs source', href: 'https://github.com/dnusinow/rcrs' }],
      expressiveCode: { shiki: { langs: [{ ...grammar, aliases: ['rc'] }] } },
      plugins: [codeblocks(), linksValidator({ exclude: linksValidatorExclude, errorOnRelativeLinks: false })],
      sidebar: [
        { label: 'Overview', slug: '' },
        { label: 'Language', items: [
          { label: 'Lexer and parser', slug: 'syntax' },
          { label: 'Evaluation and processes', slug: 'runtime' },
          { label: 'Structured data', slug: 'data' },
        ] },
        { label: 'Interactive shell', items: [
          { label: 'Session and line editor', slug: 'interactive' },
          { label: 'Completion, help, and tutorial', slug: 'completion' },
          { label: 'Menus and Starship', slug: 'extensions' },
        ] },
        { label: 'Tools', items: [
          { label: 'Analysis and editor clients', slug: 'integrations' },
          { label: 'Browser lab', slug: 'lab' },
        ] },
      ],
    }),
    mdx(),
  ],
});
