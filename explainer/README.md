# rcrs internals

An illustrated source guide to rcrs. Run these commands from this directory with Node.js 22.12 or newer.

```sh
npm ci
npm run dev
```

Open the local URL Astro prints. Run `npm run build` to produce a static site in `dist/` and `npm run preview` to check that build. Serve at the origin root. Set `EXPLAINER_SITE` to the public origin during a hosted build so canonical and share image URLs resolve there.

The chapters live in `src/content/docs/`. Starlight handles navigation and search. Starlight Codeblocks adds code focus and shell transcript copying. The site uses the repository’s own rcrs TextMate grammar for rc examples. The browser lab has its own Rust crate and build instructions under `lab/`.
