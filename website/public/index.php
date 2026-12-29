<?php
declare(strict_types=1);
require __DIR__ . '/inc/bootstrap.php';

$release = gh_latest();
$platform = detect_platform($_SERVER['HTTP_USER_AGENT'] ?? '');
$download = primary_download($platform, $release);
$version = $release['tag'];

$jsonld = json_encode([
    '@context' => 'https://schema.org',
    '@type' => 'SoftwareApplication',
    'name' => 'Coocoo',
    'description' => 'Say what should happen in your software projects, and a team of AI agents gets to work on your own computers. A coordinator per project hands out the work and comes to you for decisions.',
    'applicationCategory' => 'DeveloperApplication',
    'operatingSystem' => 'macOS, Windows, Linux',
    'softwareVersion' => ltrim($version, 'v'),
    'url' => site('site_url') . '/',
    'downloadUrl' => $release['html_url'],
    'license' => 'https://opensource.org/licenses/MIT',
    'offers' => ['@type' => 'Offer', 'price' => '0', 'priceCurrency' => 'EUR'],
    'publisher' => ['@type' => 'Organization', 'name' => 'YuzuHub UG (haftungsbeschränkt)', 'url' => site('legal')['website']],
], JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_HEX_TAG);

page_head([
    'title' => 'Coocoo: say what you want done, then get on with your day',
    'description' => 'A team of AI agents works on your software projects, on your own computers, and comes to you for decisions. Free and open source.',
    'path' => '/',
    'jsonld' => $jsonld,
    'vary_ua' => true,
    'body_class' => 'home',
    'world' => true,
]);

/** The still picture of a scene: shown without the 3D view, and until it has drawn its first frame. */
function still(int $n, string $alt): void
{
    $wide = asset("assets/img/scene-$n-wide.webp");
    $tall = asset("assets/img/scene-$n-tall.webp");
    ?>
<picture class="still"><source media="(max-aspect-ratio: 1/1)" srcset="<?= e($tall) ?>" width="840" height="1680"><img src="<?= e($wide) ?>" width="1600" height="1000" alt="<?= e($alt) ?>"<?= $n === 0 ? ' fetchpriority="high"' : ' loading="lazy"' ?> decoding="async"></picture>
<?php
}
?>
<canvas id="world" aria-hidden="true"></canvas>
<div class="labels" aria-hidden="true">
  <?php foreach (['Spec', 'Plan', 'Code', 'Test', 'Review'] as $i => $station): ?>
  <span data-label="line:<?= $i ?>" data-at="1"><?= $station ?></span>
  <?php endforeach ?>
  <span data-label="coordinator" data-at="3">The coordinator</span>
  <span data-label="agent" data-at="3">An agent</span>
  <span data-label="app" data-at="3">Your app</span>
  <span data-label="you" data-at="5">You talk to this one</span>
</div>
<main id="main">

<header class="scene hero" data-scene="0" id="top">
  <div class="pin">
    <?php still(0, 'An open double ring of folded paper, the Coocoo logo, with a glowing point in its opening. Paper birds circle around it in the morning light.') ?>
    <div class="copy">
      <h1>Say what you want done. Then get on with your&nbsp;day.</h1>
      <p class="say">A team of AI agents works on your software projects, on your own computers, and comes to you for decisions.</p>
      <div class="cta"><a class="btn primary" href="#download">Get Coocoo</a></div>
    </div>
    <a class="cue" href="#line" data-cue aria-label="See it at work"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 9 7 7 7-7"/></svg></a>
  </div>
</header>

<section class="scene long" data-scene="1" id="line">
  <div class="pin">
    <?php still(1, 'A grey assembly line with five gates comes apart. The slats of its belt fold into coloured paper birds that rise into a blue sky.') ?>
    <div class="copy">
      <h2>No more assembly&nbsp;line.</h2>
      <p class="say">A software factory puts every job through the same steps. Coocoo forms a team around yours.</p>
    </div>
  </div>
</section>

<section class="scene" data-scene="2" id="team">
  <div class="pin">
    <?php still(2, 'In the middle stands the ring, the coordinator. Six paths lead to six small tables. At each one a bird works on a piece, and the pieces become an app with photos and three plans to choose from.') ?>
    <div class="copy">
      <h2>A coordinator runs the&nbsp;team.</h2>
      <p class="say">You write “My photo app needs a paid plan.” It hands out the work and brings the pieces together.</p>
    </div>
  </div>
</section>

<section class="sheet" id="app">
  <div class="in">
    <h2>One screen for all of&nbsp;it.</h2>
    <p class="lead">What needs you is on top. Below, every agent at work.</p>
    <picture><source media="(max-aspect-ratio: 1/1)" srcset="<?= e(asset('assets/img/app-phone-needs.webp')) ?>" width="780" height="1560"><img src="<?= e(asset('assets/img/app-overview.webp')) ?>" width="2720" height="1700" alt="The overview of Coocoo. At the top, under “Needs you”, a decision with a recommended answer and a pull request to merge. Below, two computers and the agents at work." loading="lazy" decoding="async"></picture>
    <p class="note">The real app, with invented projects.</p>
  </div>
</section>

<section class="scene long" data-scene="3" id="fleet">
  <div class="pin">
    <?php still(3, 'A laptop, a desktop computer and a server at night under the stars. Each carries projects with their own glowing ring, and birds fly between them and one large ring in front.') ?>
    <div class="copy">
      <h2>All your projects, day and&nbsp;night.</h2>
      <p class="say">On one computer or several. At a usage limit, the agents wait and then carry on by themselves.</p>
    </div>
  </div>
</section>

<section class="scene dark" data-scene="4" id="decide">
  <div class="pin">
    <?php still(4, 'Everything is quiet. The birds are asleep around the ring. A single amber light is on its way to you.') ?>
    <div class="copy">
      <h2>You make the decisions.</h2>
      <p class="say">On your phone, too. Go ahead, take this&nbsp;one.</p>
    </div>
    <div class="phone" data-fade data-low role="group" aria-label="Example of a question in Coocoo">
      <div class="ui">
        <p class="ui-s"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M22 12h-6l-2 3h-4l-2-3H2M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/></svg>Needs you</p>
        <article class="need" data-need>
          <h3 id="q">Should people be able to try the photo app for free?</h3>
          <div class="opts" role="radiogroup" aria-labelledby="q">
            <button type="button" class="opt" role="radio" aria-checked="true" data-value="yes"><i></i><span>Yes, for 14 days</span><em>Recommended</em></button>
            <button type="button" class="opt" role="radio" aria-checked="false" tabindex="-1" data-value="no"><i></i><span>No, paid from day one</span></button>
          </div>
          <button type="button" class="send" data-send>Send</button>
        </article>
        <div class="calm" data-after hidden>
          <p class="c-l" role="status"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/></svg><span>Nothing needs you right now.</span></p>
          <button type="button" class="again" data-again>Decide again</button>
        </div>
      </div>
    </div>
  </div>
</section>

<section class="scene last" data-scene="5" id="download">
  <div class="pin">
    <?php still(5, 'Morning again. The paper birds circle around the ring, and the glowing point rests in its opening: the Coocoo logo.') ?>
    <div class="copy">
      <h2>What would you hand over&nbsp;first?</h2>
      <p class="say">For people with a software project of their own. You need the free coding agent <a href="https://github.com/can1357/oh-my-pi">omp</a>, a Claude or ChatGPT subscription or an API key, and a terminal&nbsp;once.</p>
      <div class="cta">
        <?php download_button($download) ?>
        <a class="btn" href="/setup" id="start">Set it up</a>
      </div>
      <p class="meta"><?php if ($platform === 'windows'): ?>The Windows app has not been tried by hand yet. <?php endif ?>Free and open source, for Mac, Windows and Linux. <a href="/good-to-know" id="facts">Good to know first</a></p>
    </div>
  </div>
</section>
</main>
<div class="sheet"><?php foot() ?></div>
<button type="button" class="pause" data-pause><svg viewBox="0 0 16 16" aria-hidden="true"><path class="i-pause" d="M4.5 3v10M11.5 3v10"/><path class="i-play" d="M4.5 2.5v11l8.5-5.5z"/></svg><span>Pause motion</span></button>
</body>
</html>
