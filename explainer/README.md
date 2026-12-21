# rcrs internals

An illustrated source guide to rcrs. Run these commands from this directory with Node.js 22.12 or newer.

```sh
npm ci
npm run dev
```

Open the local URL Astro prints. Run `npm run build` to produce a static site in `dist/` and `npm run preview` to check that build. Set `EXPLAINER_SITE` to the full public URL, including a project path such as `https://dnusinow.github.io/rcrs/`, during a hosted build. The [release guide](../docs/release.md#explainer-hosting) describes the Pages deployment.

The chapters live in `src/content/docs/`. Starlight handles navigation and search. Starlight Codeblocks adds code focus and shell transcript copying. The site uses the repository’s own rcrs TextMate grammar for rc examples. The browser lab has its own Rust crate and build instructions under `lab/`.
