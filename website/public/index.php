<?php
declare(strict_types=1);
require __DIR__ . '/inc/bootstrap.php';

$release = gh_latest();
$platform = detect_platform($_SERVER['HTTP_USER_AGENT'] ?? '');
$download = primary_download($platform, $release);
$installers = release_installers($release);
$version = $release['tag'];

$jsonld = json_encode([
    '@context' => 'https://schema.org',
    '@type' => 'SoftwareApplication',
    'name' => 'Coocoo',
    'description' => 'Say what should happen in your software projects, and a team of AI agents gets to work on your own computers. A coordinator per project hands out the work; only real decisions reach you.',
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
    'description' => 'A team of AI agents takes on your software projects, on your own computers: it shares out the work, keeps going overnight and comes to you for the decisions.',
    'path' => '/',
    'jsonld' => $jsonld,
    'vary_ua' => true,
    'body_class' => 'home',
    'world' => true,
]);

function download_button(array $download, array $release): void
{
    ?>
<a class="btn primary" href="<?= e($download['href']) ?>" data-download<?= download_data_attrs($release) ?>><span data-download-label><?= e($download['label']) ?></span></a>
<?php
}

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
  <span data-label="spark" data-at="2">Your sentence</span>
  <span data-label="coordinator" data-at="3">The coordinator</span>
  <span data-label="agent" data-at="3">An agent</span>
  <span data-label="app" data-at="3">Your app</span>
  <span data-label="forum" data-at="4">The Forum</span>
  <span data-label="you" data-at="5">You talk to this one</span>
  <span data-label="laptop" data-at="5">Your laptop</span>
  <span data-label="desktop" data-at="5">Another computer</span>
  <span data-label="server" data-at="5">A server</span>
  <span data-label="improver" data-at="8">The Improver</span>
</div>
<main id="main">

<header class="scene hero" data-scene="0" id="top">
  <div class="pin">
    <?php still(0, 'An open double ring of folded paper, the Coocoo logo, with a glowing point in its opening. Paper birds circle around it in the morning light.') ?>
    <div class="copy">
      <h1>Say what you want done. Then get on with your&nbsp;day.</h1>
      <p class="strip" data-strip><span class="typed">My photo app needs a paid plan.</span><i data-spark aria-hidden="true"></i></p>
      <p class="say">A team of AI agents takes on your software projects, on your own computers. They share out the work, keep at it overnight, and come to you for the decisions.</p>
      <div class="cta">
        <?php download_button($download, $release) ?>
      </div>
      <p class="meta">Free and open source. You bring your own AI subscription.</p>
    </div>
    <a class="cue" href="#line" data-cue><span>See what happens</span><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 9 7 7 7-7"/></svg></a>
  </div>
</header>

<section class="scene" data-scene="1" id="line">
  <div class="pin">
    <?php still(1, 'A grey conveyor belt runs through five identical gates: spec, plan, code, test, review. The same block moves along it over and over.') ?>
    <div class="copy">
      <h2>Until now, AI helpers needed a boss:&nbsp;you.</h2>
      <p class="say">To get more out of them, people build a factory: a fixed line of steps that you set up, watch, repair, and rebuild when something new comes along.</p>
      <p class="tech" data-low>The software factory: spec, plan, code, test, review. Agents fill fixed stations, output drops out at the end, and whoever built the line keeps tuning it.</p>
    </div>
  </div>
</section>

<section class="scene" data-scene="2" id="free">
  <div class="pin">
    <?php still(2, 'The line has come apart. The slats of the belt have folded into coloured paper birds that rise together into a blue sky.') ?>
    <div class="copy">
      <h2>Now you only say what you&nbsp;want.</h2>
      <p class="say">No line to build, no steps to wire up. The right team forms around your job, and a different one around the next.</p>
      <p class="tech" data-low>No pipeline, no graph, no roles to define up front. Who does what is decided per task, while the work is running. Tests, a reviewer or a pull request are part of it when your rules ask for them.</p>
    </div>
  </div>
</section>

<section class="scene" data-scene="3" id="team">
  <div class="pin">
    <?php still(3, 'In the middle stands the ring, the coordinator. Six paths lead to six small tables. At each one a bird works on a piece, and the pieces become an app with photos and three plans to choose from.') ?>
    <div class="copy">
      <h2>Somebody else runs the&nbsp;team.</h2>
      <p class="say">A coordinator takes your job, finds the right ones for it and puts the finished pieces together. You don’t assign, remind or chase.</p>
      <p class="tech" data-low>Every project has a coordinator. It hands a task to an agent that fits or starts a new one, in its own git worktree and branch when others are at work, on a model picked by your rules. It asks once per kind of task and keeps the answer in the repository.</p>
    </div>
  </div>
</section>

<section class="scene" data-scene="4" id="forum">
  <div class="pin">
    <?php still(4, 'Birds carry small notes to a notice board and read what others have pinned there.') ?>
    <div class="copy">
      <h2>They sort things out among themselves.</h2>
      <p class="say">What one finds out, it pins to a board for the others. Finished work is reported by itself. You are no longer the messenger.</p>
      <p class="tech" data-low>The Forum holds findings with their evidence, questions, and claims on what only one agent can use at a time, like a port or a heavy build. Results are reported to the coordinator on their own and start the next step, such as the merge.</p>
    </div>
  </div>
</section>

<section class="scene" data-scene="5" id="fleet">
  <div class="pin">
    <?php still(5, 'Seen from far away: the project stood on a laptop. Next to it a desktop computer and a server carry more projects, each with its own ring. Birds fly between them and one large ring in front.') ?>
    <div class="copy">
      <h2>All your projects move. You&nbsp;talk&nbsp;to&nbsp;one.</h2>
      <p class="say">That was one project. Have several, on several computers. One chief coordinator knows who looks after what, and brings you the results.</p>
      <p class="tech" data-low>The Fleet Coordinator leads the project coordinators on every linked machine. It hands them work, gets their reports, and passes their questions on to you. Machines link over your network, Tailscale or SSH.</p>
    </div>
  </div>
</section>

<section class="scene dark" data-scene="6" id="night">
  <div class="pin">
    <?php still(6, 'The same computers at night under the stars. The rings glow, the birds keep flying. One project rests for a while.') ?>
    <div class="copy">
      <h2>It goes on while you&nbsp;sleep.</h2>
      <ul class="hours" aria-label="A night, as an example">
        <li><b>23:40</b> Your AI subscription hits its limit. The agents pause.</li>
        <li><b>02:00</b> The limit is over. They go on where they stopped.</li>
        <li><b>08:00</b> One message: what got finished, and what needs you.</li>
      </ul>
      <p class="tech" data-low>When a usage limit with a known end is reached, agents pause instead of failing and resume the interrupted turn once the window resets. Messages, reports and open questions survive a restart of Coocoo.</p>
    </div>
  </div>
</section>

<section class="scene dark" data-scene="7" id="decide">
  <div class="pin">
    <?php still(7, 'Everything is quiet. The birds are asleep around the ring. A single amber light is on its way to you.') ?>
    <div class="copy">
      <h2>What is left for you: the&nbsp;decisions.</h2>
      <p class="say">They wait for you in one list, on your phone too, while the others carry on. Go ahead, decide this one.</p>
      <p class="tech" data-low>“Needs you” collects questions, approvals and decisions from every machine. Coordinators answer what your rules already settle. Secrets and permissions always come to you.</p>
    </div>
    <div class="phone" data-fade data-low role="group" aria-label="Example of a question in Coocoo">
      <div class="ui">
        <p class="ui-h">Overview</p>
        <p class="ui-s"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M22 12h-6l-2 3h-4l-2-3H2M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/></svg>Needs you</p>
        <article class="need" data-need>
          <p class="n-h"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2zM13 8H7M17 12H7"/></svg><b>Decision</b><span>Photo app</span><small>2m</small></p>
          <h3 id="q">Should people be able to try it for free?</h3>
          <p class="n-r">Everything else is ready.</p>
          <div class="opts" role="radiogroup" aria-labelledby="q">
            <button type="button" class="opt" role="radio" aria-checked="true" data-value="yes" data-text="Yes, for 14 days" data-result="Everybody can try it for 14 days."><i></i><span>Yes, for 14 days</span><em>Recommended</em></button>
            <button type="button" class="opt" role="radio" aria-checked="false" tabindex="-1" data-value="no" data-text="No, paid from day one" data-result="It is paid from day one."><i></i><span>No, paid from day one</span></button>
          </div>
          <button type="button" class="send" data-send>Send “Yes, for 14 days”</button>
          <p class="n-f">Your answer goes to Photo app coordinator.</p>
        </article>
        <div class="calm" data-after hidden>
          <p class="c-l" role="status"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/></svg><span>Nothing needs you right now.</span></p>
          <p class="n-r"><b data-outcome></b> The team is back at work.</p>
          <button type="button" class="again" data-again>Decide again</button>
        </div>
      </div>
    </div>
  </div>
</section>

<section class="scene" data-scene="8" id="improve">
  <div class="pin">
    <?php still(8, 'A path full of knots, coloured red. A green ring travels along it and leaves the path straight and green behind it. At its end the pile of finished blocks grows.') ?>
    <div class="copy">
      <h2>And it improves how it&nbsp;works.</h2>
      <p class="say">Switch on the Improver, and it watches the others. It counts what keeps going wrong, gets one small thing changed, and counts again.</p>
      <article class="post" aria-label="Example of a post by the Improver">
        <p class="p-m"><span class="p-ex">Invented example</span><b>Result</b></p>
        <h3>Two agents no longer block each other</h3>
        <div class="p-n"><p><small>before</small>1 in 6</p><p><small>now</small>1 in 50<span>jobs had to be started again</span></p></div>
      </article>
      <p class="tech" data-low>In a factory you tune the line. Here the Improver does: a starting value first, a small reversible change, then the value after it. It only suggests until you allow more, and it uses your quota.</p>
    </div>
  </div>
</section>

<div class="sheet" id="gain">
  <section class="in">
    <h2>What it takes off your hands</h2>
    <p class="lead">One agent saves you typing. Five agents give you a new job: looking after five agents. Coocoo does that job.</p>
    <ul class="gains">
      <?php foreach ([
          ['Handing out work', 'You decide who does what, set everything up, and write the same briefing again.', 'You write one sentence to the coordinator. It picks who does it, and how.'],
          ['Keeping up', 'You go from window to window to see who is done, who is stuck and who is waiting.', 'Results come back to the coordinator. You read one answer.'],
          ['Being there', 'At night an agent runs into a limit or has a question, and the work stands still until you look.', 'After a limit they go on by themselves. A question waits in your list while the others carry on.'],
          ['Repairing the setup', 'Something fails every tenth time. You notice weeks later, or never.', 'The Improver counts it, suggests a fix and checks whether it helped.'],
      ] as [$job, $before, $now]): ?>
      <li><h3><?= $job ?></h3><p><b>Today</b> <?= $before ?></p><p><b>With Coocoo</b> <?= $now ?></p></li>
      <?php endforeach ?>
    </ul>
  </section>

  <section class="in" id="after">
    <h2>For experts: after the&nbsp;factory</h2>
    <p class="lead">What is different, point by point. “Factory” means the usual design: a fixed pipeline of agents from spec to pull request.</p>
    <div class="versus" role="table" aria-label="Software factory and Coocoo compared">
      <div role="row" class="v-h"><span role="columnheader"></span><span role="columnheader">Factory</span><span role="columnheader">Coocoo</span></div>
      <?php foreach ([
          ['Who decides the steps', 'You, in advance, when you design the pipeline.', 'The project’s coordinator, per task, while the work runs. It can change course after every report.'],
          ['Who does the work', 'A fixed role per station.', 'An existing agent that fits, or a new one. Idle agents are archived and merged worktrees removed.'],
          ['Which model', 'Set per station.', 'Your rules in <code>.coocoo/coordinator.md</code>. For a new kind of task the coordinator asks once and writes the answer down.'],
          ['What agents know', 'What the station before hands over.', 'They search the Forum of their machine: findings with evidence, open questions, and claims on what only one can use.'],
          ['Who checks the work', 'A test and a review station, the same for every job.', 'What your rules ask for: tests, a second agent as reviewer, or a pull request you merge yourself. A project’s board can open one for every finished card. Without such a rule the coordinator decides.'],
          ['More than one project', 'One line each.', 'A Fleet Coordinator leads the project coordinators across all linked machines.'],
          ['Your part', 'Write the spec, review the output, keep the line running.', 'Say what should happen. Answer what is really yours to decide.'],
          ['How it gets better', 'You tune the line.', 'The Improver measures, gets a small change made and measures again. You decide how far it may go.'],
      ] as [$what, $factory, $coocoo]): ?>
      <div role="row"><span role="rowheader"><?= $what ?></span><span role="cell"><?= $factory ?></span><span role="cell"><?= $coocoo ?></span></div>
      <?php endforeach ?>
    </div>
  </section>

  <section class="in two">
    <div>
      <h2>What it looks like</h2>
      <p class="lead">You write to the coordinator as you would to a colleague. What its agents report folds into one line. What you asked for, errors and questions stay open.</p>
      <p>Every agent also has its own chat, terminal, browser and diff, on every device. You can take over at any point.</p>
    </div>
    <figure class="chat">
      <div class="ui">
        <p class="t-b"><b>Task</b><span>Paid plan for the photo app: plans page, checkout, invoices.</span><small>4/5</small></p>
        <p class="t-u">My photo app needs a paid plan.</p>
        <p class="t-a">I split this into three tasks. The plans page and the checkout go to new agents on their own branches. Invoices go to the agent that built the accounts, it knows the code.</p>
        <p class="t-f"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75"/><circle cx="9" cy="7" r="4"/></svg><span>4 reports from agents, nothing for you<small>52 min · Last: Checkout is merged, all tests pass</small></span></p>
        <p class="t-a">The paid plan is ready on the test address. One thing is left for you: a free trial, yes or no? It is in <em>Needs you</em>.</p>
      </div>
      <figcaption>Illustration with an invented project.</figcaption>
    </figure>
  </section>

  <section class="in">
    <h2>Good to know first</h2>
    <dl class="facts">
      <div><dt>It needs an AI subscription or key</dt><dd>Coocoo brings no model of its own. It runs <a href="https://github.com/can1357/oh-my-pi">omp</a>, an open source coding agent, with the accounts you already have.</dd></div>
      <div><dt>Coordinators can be wrong</dt><dd>They are language models that follow instructions. That is why the hard limits are in the program: before uncommitted files or unmerged commits are deleted, Coocoo itself asks you. And the steps can differ from job to job: what must always happen belongs in your rules.</dd></div>
      <div><dt>Looking after things costs, too</dt><dd>A coordinator’s daily round and the Improver use your quota. Four rounds of the Improver we measured came to $0.65 to $1.55 each at API prices, that is $39 to $93 a month at two rounds a day. Rounds are skipped when nothing happened. And several agents use up a subscription faster than one.</dd></div>
      <div><dt>It runs on your machines</dt><dd>Projects, chats and keys stay on your computers. What an agent reads goes to the model provider you chose. Agents run as your user, so give them a machine you trust them with.</dd></div>
      <div><dt>In the background it is small</dt><dd>With nothing to do, Coocoo takes <?= e(site('stats')['daemon_rss_mb']) ?> MB of memory and no measurable processor time (version <?= e(site('stats')['version']) ?>, fresh install on Linux, <?= e(site('stats')['measured']) ?>). Agents need more while they work, and go to sleep when idle.</dd></div>
      <div><dt>Do I have to be a programmer?</dt><dd>Not to say what you want. But Coocoo is made for people with software projects of their own, and setting it up takes a terminal.</dd></div>
    </dl>
  </section>
</div>

<section class="scene last" data-scene="9" id="download">
  <div class="pin">
    <?php still(9, 'Morning again. The paper birds circle around the ring, and the glowing point rests in its opening: the Coocoo logo.') ?>
    <div class="copy">
      <h2>What would you hand over&nbsp;first?</h2>
      <p class="say">You need a software project, a computer that may stay on, an AI subscription, and a terminal once, to set it up.</p>
      <div class="cta">
        <?php download_button($download, $release) ?>
        <a class="btn" href="<?= e(repo_url()) ?>">Source on GitHub</a>
      </div>
      <?php if ($installers !== []): ?>
      <ul class="os">
        <?php foreach ($installers as $kind => $asset): ?>
        <li><a href="<?= e($asset['url']) ?>"><?= e(INSTALLER_LABELS[$kind][0] . ' ' . INSTALLER_LABELS[$kind][1]) ?></a><?php if ($asset['size'] > 0): ?> <span><?= e(fmt_size($asset['size'])) ?></span><?php endif ?></li>
        <?php endforeach ?>
      </ul>
      <?php endif ?>
      <p class="meta"><?= e($version) ?>, <a href="<?= e($release['html_url']) ?>">release notes</a></p>
    </div>
  </div>
</section>

<div class="sheet" id="start">
  <section class="in two">
    <div>
      <h2>Set it up</h2>
      <p class="lead">You need <a href="https://github.com/can1357/oh-my-pi">omp</a>, installed and logged in, and git on every machine that runs agents. A Chromium browser is optional.</p>
    </div>
    <div class="setup">
      <div class="tabs" role="tablist" aria-label="Setup">
        <button type="button" role="tab" id="tab-desktop" aria-controls="panel-desktop" aria-selected="true">Desktop</button>
        <button type="button" role="tab" id="tab-server" aria-controls="panel-server" aria-selected="false">Server</button>
        <button type="button" role="tab" id="tab-phone" aria-controls="panel-phone" aria-selected="false">Phone</button>
      </div>
      <div class="panel" data-title="Desktop" role="tabpanel" id="panel-desktop" aria-labelledby="tab-desktop">
        <ol>
          <li>Download the installer for your system and open it.</li>
          <li>Add a project. It gets a coordinator by itself.</li>
          <li>Tell the coordinator what should happen.</li>
        </ol>
        <p>Closing the window hides Coocoo in the tray. The agents keep running.</p>
      </div>
      <div class="panel" data-title="Server" role="tabpanel" id="panel-server" aria-labelledby="tab-server">
        <p>From the desktop app: <em>Hosts &amp; Settings → Add host → SSH</em>, enter <code>user@server</code> and tick <em>install</em>. Or by hand on Linux or macOS:</p>
        <div class="term"><button type="button" class="copy-btn" data-copy>Copy</button>
<code data-cmd>curl -fsSL https://coocoo.dev/install.sh | sh</code>
<code data-cmd>coocoo serve --listen 0.0.0.0:7421</code>
<code data-cmd>coocoo pair</code></div>
        <p><code>pair</code> prints a link and a QR code. Use it in a network you trust or over a VPN such as Tailscale.</p>
      </div>
      <div class="panel" data-title="Phone" role="tabpanel" id="panel-phone" aria-labelledby="tab-phone">
        <ol>
          <li>On the computer: <em>Hosts &amp; Settings → Web &amp; phone access</em>, allow other devices.</li>
          <li>Scan the QR code with your phone. It opens the same Coocoo in the browser.</li>
        </ol>
        <p>Your phone has to be in the same network or VPN.</p>
      </div>
    </div>
  </section>
  <?php foot() ?>
</div>
</main>
<button type="button" class="pause" data-pause aria-pressed="false"><svg viewBox="0 0 16 16" aria-hidden="true"><path class="i-pause" d="M4.5 3v10M11.5 3v10"/><path class="i-play" d="M4.5 2.5v11l8.5-5.5z"/></svg><span>Pause motion</span></button>
</body>
</html>
