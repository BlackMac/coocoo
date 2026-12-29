<?php
declare(strict_types=1);

function repo_url(string $suffix = ''): string
{
    return 'https://github.com/' . site('repo') . $suffix;
}

/**
 * Sends headers and prints everything up to and including the navigation.
 *
 * @param array{title:string,description:string,path:string,lang?:string,noindex?:bool,jsonld?:string,vary_ua?:bool,body_class?:string,world?:bool} $page
 */
function page_head(array $page): void
{
    header('Content-Type: text/html; charset=utf-8');
    header('Cache-Control: public, max-age=300');
    if (!empty($page['vary_ua'])) {
        header('Vary: User-Agent');
    }
    $url = rtrim((string) site('site_url'), '/') . $page['path'];
    $og = rtrim((string) site('site_url'), '/') . '/og-image.png';
    $stars = gh_stars();
    $showStars = $stars !== null && $stars >= (int) site('stars_min');
    ?>
<!doctype html>
<html lang="<?= e($page['lang'] ?? 'en') ?>">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title><?= e($page['title']) ?></title>
<meta name="description" content="<?= e($page['description']) ?>">
<?php if (!empty($page['noindex'])): ?>
<meta name="robots" content="noindex">
<?php endif ?>
<link rel="canonical" href="<?= e($url) ?>">
<meta name="theme-color" content="#a9c6f7">
<meta name="color-scheme" content="light">
<meta property="og:type" content="website">
<meta property="og:site_name" content="Coocoo">
<meta property="og:title" content="<?= e($page['title']) ?>">
<meta property="og:description" content="<?= e($page['description']) ?>">
<meta property="og:url" content="<?= e($url) ?>">
<meta property="og:image" content="<?= e($og) ?>">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta name="twitter:card" content="summary_large_image">
<meta name="twitter:title" content="<?= e($page['title']) ?>">
<meta name="twitter:description" content="<?= e($page['description']) ?>">
<meta name="twitter:image" content="<?= e($og) ?>">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="preload" href="/assets/fonts/HostGrotesk-latin.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="<?= e(asset('assets/css/site.css')) ?>">
<script src="<?= e(asset('assets/js/boot.js')) ?>"<?= !empty($page['world']) ? ' data-world="1"' : '' ?>></script>
<?php if (!empty($page['jsonld'])): ?>
<script type="application/ld+json"><?= $page['jsonld'] ?></script>
<?php endif ?>
<script src="<?= e(asset('assets/js/site.js')) ?>" defer></script>
<?php if (!empty($page['world'])): ?>
<script src="<?= e(asset('assets/js/world.js')) ?>" defer></script>
<?php endif ?>
</head>
<body class="<?= e($page['body_class'] ?? '') ?>">
<svg class="sprite" aria-hidden="true" focusable="false">
  <defs>
    <symbol id="logo" viewBox="205 205 614 614">
      <g fill="none" stroke-linecap="round"><path class="l-outer" d="M688.78 335.22A250 250 0 1 0 688.78 688.78" stroke-width="84"/><path class="l-inner" d="M603.92 420.08A130 130 0 1 0 603.92 603.92" stroke-width="64"/></g>
      <circle class="l-dot" cx="716" cy="512" r="38"/>
    </symbol>
  </defs>
</svg>
<a class="skip" href="#main">Skip to content</a>
<nav class="top" aria-label="Main">
  <a class="brand" href="/"><svg aria-hidden="true"><use href="#logo"/></svg>Coocoo</a>
  <div class="links">
    <a href="/setup">Set it up</a><a href="/good-to-know">Good to know</a><a href="/changelog">Changelog</a>
    <a href="<?= e(repo_url()) ?>">GitHub<?php if ($showStars): ?> <span class="star">★ <?= e(fmt_count((int) $stars)) ?></span><?php endif ?></a>
  </div>
  <a class="btn small" href="/#download">Download</a>
</nav>
<?php
}

/** On a phone, which cannot run Coocoo, the way to the download is a link sent to the computer. */
function download_button(array $download): void
{
    ?>
<a class="btn primary" href="<?= e($download['href']) ?>" <?= $download['installer'] ? 'data-download' : 'data-share' ?>><span data-label-text><?= e($download['label']) ?></span></a>
<?php
}

function page_foot(): void
{
    foot();
    echo "</body>\n</html>\n";
}

function foot(): void
{
    ?>
<footer class="foot">
  <a class="brand" href="/"><svg aria-hidden="true"><use href="#logo"/></svg>Coocoo</a>
  <span>MIT licence. Made by <a href="<?= e(site('legal')['website']) ?>">YuzuHub</a> in Düsseldorf.</span>
  <div class="r">
    <a href="/setup">Set it up</a><a href="/good-to-know">Good to know</a><a href="/changelog">Changelog</a><a href="<?= e(repo_url()) ?>">GitHub</a><a href="/impressum">Impressum</a><a href="/datenschutz">Datenschutz</a>
  </div>
</footer>
<?php
}
