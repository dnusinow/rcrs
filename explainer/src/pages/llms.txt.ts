import { getCollection } from 'astro:content';
import type { APIRoute } from 'astro';

export const GET: APIRoute = async () => {
  const pages = await getCollection('docs');
  const base = import.meta.env.BASE_URL.replace(/\/$/, '');
  const links = pages.sort((a, b) => a.id.localeCompare(b.id))
    .map(({ id, data }) => `- [${data.title}](${base}/${id}.md): ${data.description}`);
  return new Response(['# rcrs internals', '', '> An illustrated guide to the rc shell implementation in Rust.', '', '## Chapters', '', ...links, ''].join('\n'), {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};
