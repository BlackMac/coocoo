# coocoo.dev

The Coocoo homepage: plain PHP (≥ 8.1), no framework, no Composer, no database. It runs on
Hetzner Webhosting (Apache + PHP). The contents of `public/` are the document root.

```
public/
  index.php setup.php good-to-know.php changelog.php impressum.php datenschutz.php 404.php
  .htaccess        pretty URLs, 404, HTTPS + bare-domain redirect, security headers (CSP), compression
  inc/             config.php (site URL, repo, legal data, fallback release, measured numbers),
                   bootstrap.php, layout.php, github.php (GitHub API + file cache), ua.php (OS → installer)
  cache/           JSON cache written by PHP; denied to the web, never uploaded or deleted by the deploy
  assets/          css/site.css, js (boot, site, world), fonts (Host Grotesk, Inter, JetBrains Mono; OFL),
                   img (still pictures of the scenes, screenshots of the app)
router.php         local php -S router that mirrors .htaccess
world/             source of the 3D world: engine, geometry, camera and light (story.js), contents (world.js)
shots/             takes the screenshots of the app for the homepage and the README, with invented projects (data.mjs)
```

## The homepage and its 3D world

The homepage is one story in six scenes (`data-scene` in `index.php`), told by real text in the page.
Behind it a fixed canvas shows one paper world; the scroll position moves the camera through it. The
picture follows what Coocoo does: the ring of the logo is a coordinator, a bird is an agent, a small
table is its own branch, a big device is a host, amber is the visitor's word or a question for the
visitor. The page is one day: dawn, grey factory, noon, dusk, night, morning.

- **Little text.** The pictures and the app carry the page: one short heading and one or two short sentences for each,
  about 270 words in all, labels and buttons included. The first screen is a heading, a sentence and a button, whole on
  a phone (390 × 664) and a small laptop (1280 × 713). Before something new goes on the homepage, something else leaves it.
- **Honest before the download.** Who it is for and what it needs stand above the download button at the end, which is
  where every other “Download” leads. Approvals, reach, costs and limits are on `/good-to-know`, the steps on `/setup`.
- **Old links** to parts that are gone go to what replaced them: the list is in `boot.js`.
- **Scenes and story.** A scene of the page shows a part of the world's story while it is held (`SCENES` in `story.js`);
  the assembly line comes apart and the night falls within one scene (`long` in `site.css`). A closed laptop does not
  work: when it closes at night (`evening` in `world.js`), nothing on it glows or flies any more, and nothing moves from
  it to the other computers. The sheet with the app hides
  the jump between team and fleet, so it always fills the screen.
- **Invented projects** are marked as such.
- **Screenshots of the app** (`assets/img/app-*.webp`) come from the built interface and a faked daemon:
  `(cd ui && npm ci && npm run build)`, then `node website/shots/shots.mjs website <Chromium binary>`. Take them again when a
  release changes what they show. With `readme` instead of `website` it takes the pictures of the repository's README.
- **Scrolling always shows.** Every step of 100 px (a small swipe, one notch of a wheel) must visibly move
  something in its direction, at every place of the page. The first screen scrolls like any page. The others are held
  for 50svh or 120svh, and meanwhile `main.js` moves the words and the picture up (`DRIFT`), the camera turns, and belt and
  birds are driven on. Without 3D the page scrolls as usual. After changes to heights, camera or timing run
  `node world/scroll-check.mjs http://127.0.0.1:8080/ <Chromium binary>`, once more with `1440 900`: it lists the
  steps that change next to nothing, and should find none.
- **Three files.** `boot.js` runs before the first paint and sets `html.live` when WebGL2 is there and
  neither reduced motion nor data saver is on. `world.js` draws. `site.js` is everything else (the question to
  answer, copy buttons), also without 3D.
- **Without 3D** (no WebGL, no JavaScript, reduced motion, data saver, a lost context, or a device that is too
  slow) every scene shows a still picture of the same world, `assets/img/scene-<n>-{wide,tall}.webp`.
- **No library.** The renderer is about 400 lines of WebGL2: instanced meshes built in code, one shadow map,
  no textures. It lowers its resolution when frames take too long, stops off screen and in hidden tabs.
- **After changes in `world/`** run `world/build.sh` (esbuild 0.28.2 through `npx`) and commit
  `public/assets/js/world.js`. When a scene looks different, render its stills again:
  `node world/stills.mjs http://127.0.0.1:8080/ <Chromium binary> [scene]` (needs `playwright-core` where Node
  finds it, and ImageMagick).
- **Screenshots while the page still scrolls lie:** a browser's own screenshot can show the fixed bar and picture too
  low by the way that is left, with a stripe above. Let the scrolling come to rest first; what is really on the screen
  shows a grab of the X display.
- **For tests:** `?3d` uses 3D also with a software renderer and never gives up; `?3d&capture` draws only on
  request, `coocooWorld.draw(5.5, 4)` shows the story at 5.5 after 4 seconds of flight,
  `coocooWorld.frame()` the current scroll position, always at the same moment.
  `coocooStats()` returns draw calls, triangles and the time spent in JavaScript.

## Run locally

```sh
php -S 127.0.0.1:8080 -t website/public website/router.php
```

`php -S` ignores `.htaccess`, so the router mirrors its rewrites. To test the real Apache rules:

```sh
docker run --rm -p 127.0.0.1:8092:80 -v "$PWD/website/public:/var/www/html:ro" \
  --tmpfs /var/www/html/cache:uid=33,gid=33 php:8.4-apache sh -c \
  "a2enmod rewrite headers deflate && sed -i 's/AllowOverride None/AllowOverride All/' /etc/apache2/apache2.conf && exec apache2-foreground"
```

## GitHub data

Version, installers, stars and the changelog come from the GitHub API (`inc/github.php`), via cURL
or, without the cURL extension, PHP streams. Responses are cached in `cache/` for an hour; the
commit lists between two tags are cached permanently. A failed request (timeout 2 s) makes the site
use stale cache or the fallback in `inc/config.php` for 5 minutes without trying GitHub again, so
a page never waits on GitHub more than once. Unauthenticated, GitHub allows 60 requests per hour
per IP, which the cache stays well below. A token is optional: set `COOCOO_GITHUB_TOKEN` on the
server; never commit it.

On each release, update `fallback_release` in `inc/config.php`. What the site says must be true of
the latest normal release, which is what it offers. `stats` there is measured with the released
`coocoo` binary and an empty `COOCOO_HOME`: `VmRSS` in `/proc/<pid>/status` after 45 idle seconds,
then the CPU ticks (`/proc/<pid>/stat`, fields 14 and 15) over another 30.

## Hetzner setup

1. konsoleH → *Services → PHP configuration*: PHP 8.4 (or the `FcgidWrapper` line in `.htaccess`).
2. Point the domain `coocoo.dev` (and `www.coocoo.dev`, which redirects) at the account and enable
   a Let's Encrypt certificate. `.htaccess` redirects to `https://coocoo.dev`.
3. The upload path is the domain's document root, typically `public_html`. `cache/` must be
   writable by PHP, which it is when uploaded by the account's own FTP user.
4. The privacy policy states that Hetzner processes data on our behalf (Art. 28 GDPR): conclude the
   data processing agreement (AV-Vertrag) in konsoleH.

## Deploy

`.github/workflows/website-deploy.yml` runs on every push to `master` that changes `website/` (and by
hand via *Run workflow*): `php -l` on all files, then `lftp mirror --reverse --delete` of
`website/public/` over SFTP. `cache/*.json` on the server is neither overwritten nor deleted.
Without the secrets the upload step only logs a warning.

Repository secrets (*Settings → Secrets and variables → Actions*):

| Secret | Value |
|---|---|
| `HETZNER_SFTP_HOST` | server name from konsoleH (*Access details*), e.g. `www123.your-server.de` |
| `HETZNER_SFTP_USER` | login name of the **main FTP user** |
| `HETZNER_SFTP_KEY` | private SSH key (OpenSSH format) whose public key is uploaded in konsoleH under *Access details → Public SFTP keys*; Hetzner accepts key login only for the main FTP user |
| `HETZNER_SFTP_PASSWORD` | alternative to the key, used only when `HETZNER_SFTP_KEY` is empty; needs *Password login: Active* in konsoleH |
| `HETZNER_SFTP_PATH` | the domain's document root **relative to the SFTP root** (the account's home), e.g. `public_html/coocoo.dev`; not the server path `/usr/home/<login>/…` from konsoleH |
| `HETZNER_SFTP_KNOWN_HOSTS` | optional, output of `ssh-keyscan <host>`; without it the host key is accepted unverified |

New deploy key: `ssh-keygen -t rsa -b 4096 -N '' -f deploy_key`, then `gh secret set HETZNER_SFTP_KEY < deploy_key`,
upload `deploy_key.pub` in konsoleH (it converts the format; `ssh-keygen -e -f deploy_key.pub` gives the RFC 4716
form directly), and delete the local private key.
