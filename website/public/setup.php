<?php
declare(strict_types=1);
require __DIR__ . '/inc/bootstrap.php';

$installers = release_installers(gh_latest());

page_head([
    'title' => 'Set it up — Coocoo',
    'description' => 'Install omp and Coocoo on your computer or a server, and open it on your phone.',
    'path' => '/setup',
    'body_class' => 'subpage',
]);
?>
<main id="main" class="page guide">
  <h1>Set it up.</h1>

  <section>
    <h2>On your computer</h2>
    <ol class="steps">
      <li>Install git and <a href="https://github.com/can1357/oh-my-pi">omp</a>, the coding agent. Then start <code>omp</code> and log in with <code>/login</code>.
        <p class="os-h">Mac and Linux</p>
        <div class="term"><button type="button" class="copy-btn" data-copy>Copy</button><code data-cmd>curl -fsSL https://omp.sh/install | sh</code></div>
        <p class="os-h">Windows, in PowerShell</p>
        <div class="term"><button type="button" class="copy-btn" data-copy>Copy</button><code data-cmd>irm https://omp.sh/install.ps1 | iex</code></div></li>
      <li>Download Coocoo and open it.
        <ul class="os">
          <?php foreach ($installers as $kind => $asset): ?>
          <li><a href="<?= e($asset['url']) ?>"><?= e(INSTALLER_LABELS[$kind][0] . ' ' . INSTALLER_LABELS[$kind][1]) ?></a><?php if ($asset['size'] > 0): ?> <span><?= e(fmt_size($asset['size'])) ?></span><?php endif ?></li>
          <?php endforeach ?>
        </ul>
        <p>The Windows app has not been tried by hand yet.</p></li>
      <li>Add a project and tell its coordinator what should happen.</li>
    </ol>
    <p>Closing the window keeps the agents running. <em>Quit Coocoo</em> in the tray stops them.</p>
  </section>

  <section id="server">
    <h2>On a server</h2>
    <p>With omp and git in place, choose <em>Hosts &amp; Settings → Add host → SSH</em> in the app and tick <em>install</em>. Or by hand on Linux or macOS:</p>
    <div class="term"><button type="button" class="copy-btn" data-copy>Copy</button>
<code data-cmd>curl -fsSL https://coocoo.dev/install.sh | sh</code>
<code data-cmd>coocoo serve --listen 0.0.0.0:7421</code>
<code data-cmd>coocoo pair</code></div>
    <p><code>pair</code> prints a link and a QR code. The connection is not encrypted: use it in a network you trust or over a VPN such as Tailscale.</p>
  </section>

  <section id="phone">
    <h2>On your phone</h2>
    <p>Switch on <em>Hosts &amp; Settings → Web &amp; phone access</em> and scan the QR code. It works in the same network, and on the road with a VPN.</p>
  </section>

  <p class="next"><a href="/good-to-know">Good to know</a></p>
</main>
<?php page_foot();
