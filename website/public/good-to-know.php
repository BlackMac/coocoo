<?php
declare(strict_types=1);
require __DIR__ . '/inc/bootstrap.php';

$stats = site('stats');

page_head([
    'title' => 'Good to know — Coocoo',
    'description' => 'Who Coocoo is for, what it needs, what agents may do, how to keep merges to yourself, and what it costs.',
    'path' => '/good-to-know',
    'body_class' => 'subpage',
]);
?>
<main id="main" class="page guide">
  <h1>Good to know.</h1>

  <section id="needs">
    <h2>What you need</h2>
    <p>A software project of your own, a computer that may stay on, and a terminal once. Coocoo brings no AI model. It runs <a href="https://github.com/can1357/oh-my-pi">omp</a>, an open source coding agent, with your Claude or ChatGPT subscription or an API key. What your provider allows for automated use is in its terms.</p>
    <p>It does not start Claude Code. omp reads a project’s <code>CLAUDE.md</code> and the skills and MCP servers in its <code>.claude</code>, but not what is in <code>~/.claude</code>.</p>
  </section>

  <section id="merge">
    <h2>Nothing merged without your&nbsp;yes</h2>
    <p>As installed, the coordinator decides when a change is merged and whether somebody checks it first. To keep that for yourself, once per project:</p>
    <ol class="steps">
      <li>Add a rule in the <em>Coordinator settings</em>:
        <div class="term rule"><button type="button" class="copy-btn" data-copy>Copy</button><code data-cmd>Never merge. Every change ends as a pull request in “Needs you”. I merge it myself.</code></div></li>
      <li>On the project’s board, set <em>When a card is done</em> to <em>Commit + push + pull request</em>.</li>
      <li>For a hard lock, protect the branch on GitHub: a second person must approve, admins included. Agents work with your login, and a rule is only an instruction to a language model.</li>
    </ol>
  </section>

  <section id="safety">
    <h2>What agents can reach</h2>
    <p>Agents run as your user and can reach what you can reach. Give them a machine you trust them with. Projects, chats and keys stay there, but what an agent reads goes to your model provider.</p>
    <p>Coordinators can be wrong. Before uncommitted files or unmerged commits are deleted, Coocoo itself asks you.</p>
  </section>

  <section id="cost">
    <h2>What it costs</h2>
    <p>Coocoo is free. The agents use your subscription or key, and several use it up faster than one. When 10&nbsp;% or less of a short limit is left, such as five hours, what agents start by themselves waits. At the limit, the agents wait and then carry on by themselves.</p>
    <p>One example: an agent built a feature of Coocoo in two and a half hours, for about $15 at API prices.</p>
    <p id="improver">The Improver looks for friction in how your agents work and suggests small fixes. It is off at first. A round cost $0.65 to $1.55 in our measurements.</p>
    <p>Idle, Coocoo itself takes <?= e($stats['daemon_rss_mb']) ?> MB of memory (<?= e($stats['version']) ?>, fresh install on Linux).</p>
  </section>

  <section id="factory">
    <h2>Compared with a software&nbsp;factory</h2>
    <p>There is no pipeline to define. The project’s coordinator decides the steps for each task and can change course after every report. It gives work to an agent that fits or starts a new one, in its own git worktree when others are at work.</p>
    <p>Models, tests, a reviewer: your rules in <code>.coocoo/coordinator.md</code> say what must always happen.</p>
  </section>

  <p class="next"><a href="/setup">Set it up</a></p>
</main>
<?php page_foot();
