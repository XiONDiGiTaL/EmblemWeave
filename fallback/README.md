# Cloudflare fallback

This folder is the source for the static fallback at
<https://emblemweave.xiondigital.workers.dev>. It is a separate Cloudflare Worker
named `emblemweave`, not the GitHub Pages site.

| File | Purpose |
| --- | --- |
| `index.html` | The static fallback page. No scripts, cookies or tracking. |
| `emblem.webp` | The new EmblemWeave emblem, a 192×192 transparent WebP generated from `assets/branding/icon-source.png`. |
| `release.json` | The public release metadata served at `/release.json`. |
| `worker.js` | Serves known assets and returns a clean 404 for every other path. |
| `wrangler.jsonc` | The Worker name, entry point, compatibility date and static asset settings. |
| `.assetsignore` | Keeps the README, Worker source, Wrangler config and temporary directory out of the public asset upload. |

The Worker uses static assets with `html_handling: auto-trailing-slash` and
`not_found_handling: none`. Deploy the files in this folder together. The Worker
source is uploaded as `worker.js`; `index.html`, `emblem.webp` and `release.json`
are the public assets.

## At a release

1. Set `index.html` and `release.json` to the published stable version and the exact
   Windows and Linux asset URLs. Note any published historical prerelease separately and keep
   `release.json` on the stable release.
2. Commit and push the source.
3. Deploy the asset set to the `emblemweave` Worker from the repository root:

   ```sh
   npx wrangler deploy --config fallback/wrangler.jsonc
   ```

4. Check `https://emblemweave.xiondigital.workers.dev/`,
   `/release.json`, and a deliberately missing path (expect 404).
5. Do not announce the release from the fallback before the GitHub release and
   the site are live.
