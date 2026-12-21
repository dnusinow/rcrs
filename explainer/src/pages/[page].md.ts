import { getCollection } from 'astro:content';
import type { APIRoute, GetStaticPaths } from 'astro';

export const getStaticPaths = (async () => {
  const entries = await getCollection('docs');
  return entries.map(({ id, data, body }) => ({
    params: { page: id },
    props: { title: data.title, body: body ?? '' },
  }));
}) satisfies GetStaticPaths;

export const GET: APIRoute = ({ props }) => {
  const base = import.meta.env.BASE_URL.replace(/\/$/, '');
  const body = props.body
    .replace(/\]\(\.\.?\/([^)]*)\)/g, (_, path) => `](${base}/${path})`)
    .replace(/^import .*;\n/gm, '')
    .replace(/^\s*<Card title="([^"]+)">\n[ \t]*/gm, '\n\n### $1\n\n')
    .replace(/^[ \t]*<\/?(?:CardGrid|Card|ShellMap|BrowserLab)\b[^>]*>\n/gm, '');
  return new Response(`# ${props.title}\n\n${body.trim()}\n`, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
