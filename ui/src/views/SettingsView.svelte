<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { copyText } from '../lib/clipboard';
  import { bytes } from '../lib/format';
  import { notificationsEnabled, notificationsSupported, push, pushAvailable, pushPrefs, pushRequiresInstall, registerPush, sendTestPush, setNotifications, setPushPrefs } from '../lib/notify.svelte';
  import { clientId } from '../lib/track';
  import type { HostInfo, InsightsSettings, NetworkInfo, PushDeviceInfo, PushPrefs } from '../lib/protocol';
  import { ui, type ThemePref } from '../lib/ui.svelte';
  import { Copy, Laptop, Monitor, Moon, Plus, Server, Sun, Trash2, Cloud, Bell, Check, CircleAlert, Download, RefreshCw, RotateCcw, Settings } from '../lib/icons';
  import { desktopUpdate } from '../lib/desktop-update.svelte';
  import { INTRODUCTIONS } from '../introductions';
  import { EDITORS, defaultSshTarget, editor, isThisComputer, setEditorApp, setSshTarget } from '../lib/editor.svelte';
  import HostDot from '../components/HostDot.svelte';
  import RefusalSettings from '../components/RefusalSettings.svelte';
  import { href } from '../lib/router.svelte';
  import InlineEdit from '../components/InlineEdit.svelte';

  $effect(() => fleet.watchStats());

  const improver = $derived(fleet.improverRoles[0]);
  /** Between two hosts. */
  const leaving = $derived(Object.values(fleet.improvers).find((s) => s.moving?.state === 'paused')?.moving);

  /** `undefined`: not known yet, or an older daemon without the switch. */
  let introsOff = $state<boolean>();
  $effect(() => {
    if (fleet.conn !== 'open') return;
    fleet.call('intro.settings', undefined).then(
      (s) => (introsOff = s.off),
      () => {},
    );
  });
  async function introduceFeatures(box: HTMLInputElement) {
    try {
      introsOff = (await fleet.call('intro.settings', { off: !box.checked })).off;
    } catch (err) {
      ui.error('Could not change the introductions', err);
    }
    box.checked = !introsOff;
  }

  let reveal = $state(false);
  let notify = $state(notificationsEnabled());
  let prefs = $state(pushPrefs());
  let devices = $state<PushDeviceInfo[]>([]);
  const pushed = $derived(devices.filter((d) => !d.itself));
  const myClientId = clientId();
  /** Under this id the desktop app's shell, which shows its notifications, asks the daemon. */
  const SHELL = 'desktop-app';
  let shellPrefs = $state<PushPrefs>();

  $effect(() => {
    if (fleet.native || (notify && push.state !== 'registering' && pushAvailable() && !pushRequiresInstall())) {
      fleet
        .call('push.devices', undefined)
        .then((d) => {
          devices = d;
          if (fleet.native) shellPrefs = d.find((x) => x.clientId === SHELL)?.prefs;
        })
        .catch(() => {});
    }
  });

  async function changeShellPrefs(change: Partial<PushPrefs>) {
    try {
      await fleet.call('push.setPrefs', { clientId: SHELL, prefs: change });
      shellPrefs = { ...shellPrefs!, ...change };
    } catch (err) {
      ui.error('Could not save the notification settings', err);
    }
  }

  async function changePrefs(change: Partial<typeof prefs>) {
    prefs = { ...prefs, ...change };
    await setPushPrefs(change);
  }

  function deviceLabel(d: PushDeviceInfo): string {
    return d.device === 'phone' ? 'Phone' : d.device === 'desktop' ? 'Desktop' : 'Browser';
  }

  const THEMES: { id: ThemePref; label: string; icon: typeof Sun }[] = [
    { id: 'system', label: 'System', icon: Monitor },
    { id: 'light', label: 'Light', icon: Sun },
    { id: 'dark', label: 'Dark', icon: Moon },
  ];

  function rename(h: HostInfo, name: string) {
    fleet
      .call('hosts.rename', { id: h.id, name })
      .then((nh) => (fleet.hosts[nh.id] = nh))
      .catch((err) => ui.error('Rename failed', err));
  }

  function remove(h: HostInfo) {
    ui.dialog = {
      kind: 'confirm',
      title: 'Remove host',
      message: `Disconnect ${h.name} and remove it from the fleet? Agents on it keep running on that machine.`,
      action: 'Remove host',
      danger: true,
      run: async () => {
        await fleet.call('hosts.remove', { id: h.id });
        delete fleet.hosts[h.id];
      },
    };
  }

  function copy(t: string, what: string) {
    copyText(t).then(() => ui.toast('success', `${what} copied`), (err) => ui.error('Copy failed', err));
  }

  let switching = $state(false);
  async function toggleNotify(on: boolean) {
    switching = true;
    try {
      notify = await setNotifications(on);
    } finally {
      switching = false;
    }
    if (on && !notify) ui.toast('error', 'Notifications are blocked', 'Allow them for this site in the browser settings.');
  }

  let testing = $state(false);
  async function testPush() {
    testing = true;
    try {
      await sendTestPush();
      ui.toast('success', 'Test message sent', 'It should appear in a few seconds. If not, allow notifications for Coocoo in the settings of this device and check its focus mode.');
    } catch (err) {
      ui.error('The test message did not go out', err);
    } finally {
      testing = false;
    }
  }

  // ─── Usage log: kept per host, so each online host is configured on its own ──────────────
  const RETENTION = [
    { days: 30, label: '30 days' },
    { days: 90, label: '90 days' },
    { days: 180, label: '180 days' },
    { days: 365, label: '1 year' },
    { days: 0, label: 'Forever' },
  ];
  const onlineHosts = $derived(fleet.hostList.filter((h) => h.online));
  let usageLog = $state<Record<string, InsightsSettings>>({});
  /** Hosts already asked (plain set: the effect must not re-run when an answer arrives). */
  const requested = new Set<string>();

  $effect(() => {
    for (const h of onlineHosts) {
      if (requested.has(h.id)) continue;
      requested.add(h.id);
      fleet
        .call('insights.settings', undefined, h.id)
        .then((s) => (usageLog[h.id] = s))
        .catch((err) => {
          requested.delete(h.id);
          ui.error(`Could not load the usage log settings of ${h.name}`, err);
        });
    }
  });

  // ─── What is kept of the short usage window, per host ─────────────────────────────────────
  const RESERVES = [0, 5, 10, 20, 30, 50];
  /** `null`: an older host that keeps nothing. */
  let reserve = $state<Record<string, number | null>>({});
  const reserveAsked = new Set<string>();

  $effect(() => {
    for (const h of onlineHosts) {
      if (reserveAsked.has(h.id)) continue;
      reserveAsked.add(h.id);
      fleet
        .call('quota.settings', undefined, h.id)
        .then((s) => (reserve[h.id] = s.reservePercent))
        .catch((err) => {
          if ((err as { code?: string }).code === 'unknown_method') reserve[h.id] = null;
          else reserveAsked.delete(h.id);
        });
    }
  });

  function keep(h: HostInfo, reservePercent: number) {
    fleet
      .call('quota.settings', { reservePercent }, h.id)
      .then((s) => (reserve[h.id] = s.reservePercent))
      .catch((err) => ui.error('Could not change the reserve', err));
  }

  function updateLog(h: HostInfo, change: { enabled?: boolean; retentionDays?: number }) {
    fleet
      .call('insights.settings', change, h.id)
      .then((s) => (usageLog[h.id] = s))
      .catch((err) => ui.error('Could not change the usage log', err));
  }

  function clearLog(h: HostInfo) {
    ui.dialog = {
      kind: 'confirm',
      title: 'Delete usage log',
      message: `Delete the usage log of ${h.name}? The Workflows tab then only shows what can be reconstructed from agent histories.`,
      action: 'Delete log',
      danger: true,
      run: async () => {
        usageLog[h.id] = await fleet.call('insights.clear', undefined, h.id);
      },
    };
  }

  // ─── Web & phone access: where each host's daemon listens ─────────────────────────────────
  let netHostId = $state('');
  const netHost = $derived(onlineHosts.find((h) => h.id === netHostId) ?? onlineHosts.find((h) => h.id === fleet.homeId) ?? onlineHosts[0]);
  let network = $state<Record<string, NetworkInfo>>({});
  let netBusy = $state(false);
  let linkIndex = $state(0);
  let showQr = $state(false);
  const net = $derived(netHost ? network[netHost.id] : undefined);
  const link = $derived(net?.links[Math.min(linkIndex, net.links.length - 1)]);
  const masked = $derived(link ? link.url.replace(/token=[^&]+/, 'token=••••••••••••') : '');
  /** The setting as stored: in the desktop fallback the daemon runs on loopback whatever it says. */
  const netOn = $derived(net ? (net.overridden === 'fallback' ? !isLoopback(net.configured) : net.allowNetwork) : false);
  /** A remote host reached by its fleet link over the network: switching it off would cut the link. */
  const cutsFleetLink = $derived(!!net && netHost?.id !== fleet.homeId && net.connection === 'fleetLink');

  function isLoopback(addr: string): boolean {
    return /^(127\.|\[::1\]|\[::ffff:127\.)/.test(addr);
  }

  function port(addr: string): string {
    return addr.slice(addr.lastIndexOf(':') + 1);
  }

  function loadNetwork(h: HostInfo) {
    fleet
      .call('system.network', undefined, h.id)
      .then((n) => (network[h.id] = n))
      .catch((err) => ui.error(`Could not load the network settings of ${h.name}`, err));
  }

  $effect(() => {
    if (netHost && fleet.conn === 'open') loadNetwork(netHost);
  });

  function setNetwork(h: HostInfo, on: boolean, force = false) {
    netBusy = true;
    fleet
      .call('system.network', { allowNetwork: on, force }, h.id)
      .then((n) => {
        network[h.id] = n;
        linkIndex = 0;
      })
      .catch((err) => ui.error('Could not change network access', err))
      .finally(() => (netBusy = false));
  }

  function toggleNetwork(h: HostInfo, n: NetworkInfo, on: boolean) {
    if (on || n.overridden === 'fallback') return setNetwork(h, on);
    const lose: string[] = [];
    if (n.connection === 'network')
      lose.push(`This ${fleet.native ? 'window' : 'browser'} is connected to ${h.name} over the network and loses its connection; afterwards Coocoo on ${h.name} can only be opened on that computer itself.`);
    if (n.networkLinks > 0) lose.push(`${n.networkLinks === 1 ? 'One other host links' : `${n.networkLinks} other hosts link`} to ${h.name} over the network; those fleet links are cut.`);
    if (!lose.length) return setNetwork(h, false);
    ui.dialog = {
      kind: 'confirm',
      title: 'Limit to this computer',
      message: `${lose.join(' ')} Continue?`,
      action: 'Switch off network access',
      danger: true,
      run: () => setNetwork(h, false, true),
    };
  }
</script>

{#snippet morning(p: PushPrefs, change: (change: Partial<PushPrefs>) => unknown)}
  <div class="row">
    <span class="lbl">Everything at once</span>
    <label class="switch"><input type="checkbox" aria-label="Everything at once" checked={p.atOnce} onchange={(e) => change({ atOnce: e.currentTarget.checked })} /></label>
  </div>
  {#if !p.atOnce}
    <div class="row">
      <span class="lbl">Morning message at</span>
      <input
        class="input time"
        type="time"
        required
        aria-label="Morning message at"
        value={p.morningAt}
        onchange={(e) => {
          if (e.currentTarget.value) change({ morningAt: e.currentTarget.value });
          else e.currentTarget.value = p.morningAt;
        }}
      />
    </div>
  {/if}
  <div class="faint small">
    {#if p.atOnce}
      Every finished turn is announced as it happens, and there is no morning message.
    {:else}
      Only what is urgent or due at a time of day and agents that wait for you or failed are announced at once. Finished turns, decisions and to-dos of all linked hosts come once a day in one message.
    {/if}
  </div>
{/snippet}

<div class="scroll">
  <div class="page">
    <h1>Hosts &amp; Settings</h1>

    <section>
      <h2 class="section-title">
        Hosts <span class="count">{fleet.hostList.length}</span>
        <button class="btn sm add" onclick={() => (ui.dialog = { kind: 'addHost' })}><Plus size={13} /> Add host</button>
      </h2>
      <div class="card table">
        <div class="tr th">
          <span>Host</span><span>Kind</span><span>Address</span><span>Load</span><span>Versions</span><span></span>
        </div>
        {#each fleet.hostList as h (h.id)}
          {@const s = fleet.stats[h.id]}
          <div class="tr" class:off={!h.online}>
            <span class="name">
              <HostDot online={h.online} />
              <InlineEdit value={h.name} label="Host name" onsave={(n) => rename(h, n)} />
              {#if h.id === fleet.homeId}<span class="chip">this daemon</span>{/if}
            </span>
            <span class="kind">
              {#if h.kind === 'local'}<Laptop size={13} />{:else if h.kind === 'ssh'}<Server size={13} />{:else}<Cloud size={13} />{/if}
              {h.kind === 'ssh' ? 'SSH' : h.kind === 'direct' ? 'Direct' : 'Local'}
            </span>
            <span class="mono addr ellipsis" title={h.address}>{h.address ?? '—'}</span>
            <span class="num load">
              {#if s}{Math.round(s.cpu)}% · {bytes(s.memUsed)}{:else}<span class="faint">{h.online ? '—' : 'Offline'}</span>{/if}
            </span>
            <span class="ver mono">
              <span title="Coocoo">{h.version ?? '—'}</span>
              <span class="faint" title="omp">omp {h.ompVersion ?? '—'}</span>
            </span>
            <span class="acts">
              {#if h.kind !== 'local'}
                <button class="btn ghost icon sm" title="Remove host" aria-label="Remove {h.name}" onclick={() => remove(h)}><Trash2 size={13} /></button>
              {/if}
            </span>
          </div>
          {#if h.error && h.online === false}
            <div class="tr errrow"><span class="err">{h.error}</span></div>
          {/if}
        {/each}
      </div>
    </section>

    <section>
      <h2 class="section-title">
        Web &amp; phone access
        {#if onlineHosts.length > 1 && netHost}
          <select class="select host-pick" aria-label="Host" value={netHost.id} onchange={(e) => ((netHostId = e.currentTarget.value), (linkIndex = 0), (showQr = false))}>
            {#each onlineHosts as h (h.id)}<option value={h.id}>{h.name}</option>{/each}
          </select>
        {/if}
      </h2>
      <div class="card pad net">
        {#if !netHost}
          <p class="faint">No host is online.</p>
        {:else if !net}
          <p class="faint">Loading…</p>
        {:else}
          <div class="row">
            <label class="lbl" for="net-switch">Allow access from other devices on your network</label>
            <label class="switch">
              <input
                id="net-switch"
                type="checkbox"
                checked={netOn}
                disabled={netBusy || net.overridden === 'commandLine' || (netOn && cutsFleetLink)}
                onchange={(e) => {
                  const on = e.currentTarget.checked;
                  e.currentTarget.checked = netOn;
                  toggleNetwork(netHost, net, on);
                }}
              />
            </label>
          </div>
          {#if net.overridden === 'commandLine'}
            <p class="hint">
              Set on the command line: the daemon on {netHost.name} was started with <code>--listen {net.bound}</code>, which overrides this setting. Restart it without
              <code>--listen</code> to change it here.
            </p>
          {:else if net.overridden === 'fallback'}
            <p class="hint">
              Port {port(net.configured)} is used by another program, so the app runs on a temporary port ({net.bound}) that only this computer can reach. The switch is saved
              and applies when Coocoo starts again with port {port(net.configured)} free.
            </p>
          {:else if netOn && cutsFleetLink}
            <p class="hint">This fleet reaches {netHost.name} over the network, so switching it to "this computer only" would cut the link. Link it over SSH first.</p>
          {/if}
          {#if net.allowNetwork}
            {#if link}
              <p class="muted">Open this link on a phone or another computer to use Coocoo on {netHost.name} in a browser:</p>
              <div class="pair">
                {#if net.links.length > 1}
                  <select class="select" aria-label="Address" value={String(Math.min(linkIndex, net.links.length - 1))} onchange={(e) => (linkIndex = Number(e.currentTarget.value))}>
                    {#each net.links as l, i (l.host)}
                      <option value={String(i)}>{l.host}{l.kind === 'tailscale' ? ' (Tailscale)' : l.interface ? ` (${l.interface})` : ''}{l.proven ? ' · in use' : ''}</option>
                    {/each}
                  </select>
                {/if}
                <code class="ellipsis">{reveal ? link.url : masked}</code>
                <button class="btn sm" onclick={() => (reveal = !reveal)}>{reveal ? 'Hide' : 'Reveal'}</button>
                {#if link.qrSvg}<button class="btn sm" onclick={() => (showQr = !showQr)}>{showQr ? 'Hide QR' : 'QR code'}</button>{/if}
                <button class="btn sm primary" onclick={() => copy(link.url, 'Link')}><Copy size={13} /> Copy link</button>
              </div>
              {#if showQr && link.qrSvg}
                <!-- eslint-disable-next-line svelte/no-at-html-tags -- SVG generated by the daemon from the link -->
                <div class="qr" aria-label="QR code of the link">{@html link.qrSvg}</div>
              {/if}
            {:else}
              <p class="hint">Listening on {net.bound}, but no network address was found on {netHost.name}.</p>
            {/if}
          {:else if net.overridden !== 'fallback'}
            <p class="muted">Off: only {netHost.id === fleet.homeId && fleet.native ? 'this computer' : `${netHost.name} itself`} can open Coocoo ({net.bound}). Switch it on to get a link for your phone or another computer.</p>
          {/if}
          <p class="faint small">
            A link for other devices contains the access token — treat it like a password. The connection is plain HTTP, so use it on a trusted home or office network or a VPN such as
            Tailscale. On macOS, the firewall may ask once whether Coocoo may accept incoming connections.
          </p>
        {/if}
      </div>
    </section>

    <section>
      <h2 class="section-title">Improver</h2>
      <div class="card pad row">
        <span class="muted">
          {#if leaving}
            On its way to {leaving.hostName}. It pauses until that host has everything.
          {:else if improver && !fleet.host(improver.hostId)?.online}
            Paused: {improver.hostName}, where it runs, cannot be reached. In Config another host can take over.
          {:else if improver}
            On, on {fleet.host(improver.hostId)?.name ?? improver.hostName}: {improver.mode === 'arrange' ? 'arranges small things itself' : 'only suggests'}.
            <a class="chat" href="#/improver">Read its feed</a> ·
            <a class="chat" href={href({ name: 'agent', host: improver.hostId, id: improver.agentId })}>Open its chat</a>
          {:else}
            Off. It watches your agents on all linked hosts, measures where things snag, gets small improvements made and reports briefly.
          {/if}
        </span>
        <button class="btn ghost sm" onclick={() => (ui.dialog = { kind: 'intro.improver' })}>What is this?</button>
        <button class="btn sm" onclick={() => (ui.dialog = { kind: 'improver' })}><Settings size={13} /> Config</button>
      </div>
    </section>

    <section>
      <h2 class="section-title">Introductions</h2>
      <div class="card pad" style="display:flex;flex-direction:column;gap:12px">
        {#if introsOff !== undefined}
          <div class="row">
            <label class="lbl" for="introduce">Introduce features I do not use yet</label>
            <label class="switch"><input id="introduce" type="checkbox" checked={!introsOff} onchange={(e) => introduceFeatures(e.currentTarget)} /></label>
          </div>
          <span class="muted">Each one once, at most one a week, on the Overview while you are not busy there. For all your devices and linked hosts.</span>
        {/if}
        {#each INTRODUCTIONS as intro (intro.name)}
          <div class="row">
            <span>{intro.label}</span>
            <button class="btn sm" aria-label={intro.question} onclick={() => (ui.dialog = intro.dialog())}>Show</button>
          </div>
        {/each}
      </div>
    </section>

    <section>
      <h2 class="section-title">Appearance</h2>
      <div class="card pad" style="display:flex;flex-direction:column;gap:12px">
        <div class="row">
          <span>Theme</span>
          <div class="seg" role="radiogroup" aria-label="Theme">
            {#each THEMES as t (t.id)}
              <button role="radio" aria-checked={ui.themePref === t.id} class:on={ui.themePref === t.id} onclick={() => ui.setTheme(t.id)}><t.icon size={13} />{t.label}</button>
            {/each}
          </div>
        </div>
        <div class="row">
          <label class="lbl" for="fold-reports">Fold agents' reports and messages in chats when they need nothing from you</label>
          <label class="switch"><input id="fold-reports" type="checkbox" bind:checked={ui.foldReports} /></label>
        </div>
      </div>
    </section>

    <section>
      <h2 class="section-title">Editor</h2>
      <div class="card table">
        <div class="lr ed">
          <span>Open agents and projects in</span>
          <div class="seg" role="radiogroup" aria-label="Editor">
            {#each EDITORS as e (e.id)}
              <button role="radio" aria-checked={editor.app === e.id} class:on={editor.app === e.id} onclick={() => setEditorApp(e.id)}>{e.label}</button>
            {/each}
          </div>
        </div>
        {#if editor.app !== 'off'}
          <p class="muted explain">
            Directories on other hosts open over the editor's Remote-SSH. The SSH target is what <code>ssh</code> on this computer accepts: an alias from
            <code>~/.ssh/config</code> or <code>user@host</code>. Kept on this device.
          </p>
          {#each fleet.hostList as h (h.id)}
            <div class="lr ed">
              <span class="name"><HostDot online={h.online} />{h.name}</span>
              {#if isThisComputer(h.id)}
                <span class="faint">This computer: opens local folders</span>
              {:else}
                <input
                  class="input mono"
                  placeholder={defaultSshTarget(h) ?? 'user@host'}
                  value={editor.ssh[h.id] ?? ''}
                  aria-label="SSH target for {h.name}"
                  onchange={(e) => setSshTarget(h.id, e.currentTarget.value)}
                />
              {/if}
            </div>
          {/each}
        {/if}
      </div>
    </section>

    {#if notificationsSupported(fleet.native)}
      <section>
        <h2 class="section-title">Notifications</h2>
        <div class="card pad" style="display:flex;flex-direction:column;gap:12px">
          <div class="row">
            <span class="lbl"><Bell size={14} /> Notify when an agent needs input or finishes</span>
            <label class="switch"><input type="checkbox" checked={notify} disabled={switching || push.state === 'registering'} onchange={(e) => toggleNotify(e.currentTarget.checked)} /></label>
          </div>
          {#if notify}
            {#if pushRequiresInstall()}
              <div class="hint-card">
                <b>Push notifications on iPhone need Coocoo on the Home Screen.</b>
                <ol>
                  <li>Open this Coocoo in Safari</li>
                  <li>Tap <b>Share</b> → <b>Add to Home Screen</b></li>
                  <li>Open Coocoo from the Home Screen, then switch notifications on</li>
                </ol>
              </div>
            {:else if pushAvailable()}
              {#if push.state === 'registered'}
                <div class="ok-line"><span class="ok-dot"></span>This device receives push notifications — also while Coocoo is closed.</div>
                <div><button class="btn sm" disabled={testing} onclick={testPush}>{testing ? 'Sending…' : 'Send test message'}</button></div>
              {:else if push.state === 'failed'}
                <div class="hint-card" role="alert"><b>This device could not be registered for push notifications.</b> {push.error}</div>
                <div><button class="btn sm" onclick={registerPush}>Try again</button></div>
              {:else}
                <div class="faint" role="status">Registering this device…</div>
              {/if}
              <div class="row">
                <span class="lbl">Agent names in the notification</span>
                <label class="switch"><input type="checkbox" checked={prefs.agentNames} onchange={(e) => changePrefs({ agentNames: e.currentTarget.checked })} /></label>
              </div>
              <div class="row">
                <span class="lbl">Notify when an agent needs input</span>
                <label class="switch"><input type="checkbox" checked={prefs.needsYou} onchange={(e) => changePrefs({ needsYou: e.currentTarget.checked })} /></label>
              </div>
              <div class="row">
                <span class="lbl">Notify when a turn finishes or fails</span>
                <label class="switch"><input type="checkbox" checked={prefs.finished} onchange={(e) => changePrefs({ finished: e.currentTarget.checked })} /></label>
              </div>
              {@render morning(prefs, changePrefs)}
              {#if pushed.length > 0}
                <div class="devices">
                  <div class="sub-title">Registered devices</div>
                  <!-- No key: a device whose subscription was renewed is there twice until the old one is dropped. -->
                  {#each pushed as d}
                    <div class="row">
                      <span class="lbl">{deviceLabel(d)}{d.clientId === myClientId ? ' (this device)' : ''}</span>
                      <span class="faint">{new Date(d.lastSeen).toLocaleDateString()}</span>
                    </div>
                  {/each}
                </div>
              {/if}
            {:else}
              <div class="hint-card">Push notifications need HTTPS and a service worker. This address uses plain HTTP, so notifications only work while the tab is open in the background.</div>
              {@render morning(prefs, changePrefs)}
            {/if}
          {/if}
        </div>
      </section>
    {/if}

    {#if fleet.native && shellPrefs}
      <section>
        <h2 class="section-title">Notifications</h2>
        <div class="card pad" style="display:flex;flex-direction:column;gap:12px">
          {@render morning(shellPrefs, changeShellPrefs)}
        </div>
      </section>
    {/if}

    {#if fleet.native}
      <section>
        <h2 class="section-title">Desktop app</h2>
        <div class="card pad update-card">
          <div class="update-row">
            <div class="update-info">
              <span class="update-title">Coocoo Desktop</span>
              <span class="faint mono">v{desktopUpdate.currentVersion ?? __APP_VERSION__}</span>
            </div>
            <div class="update-actions">
              {#if desktopUpdate.isAvailable}
                <button
                  class="btn sm primary"
                  onclick={() => {
                    ui.dialog = {
                      kind: 'confirm',
                      title: `Update to v${desktopUpdate.availableVersion}`,
                      message: 'The app will download the update, pause any active agents, restart, and resume them. Proceed?',
                      action: 'Install and restart',
                      run: () => desktopUpdate.install(),
                    };
                  }}
                >
                  <Download size={13} /> Install v{desktopUpdate.availableVersion} and restart
                </button>
              {:else if desktopUpdate.isDownloading}
                <button class="btn sm primary" disabled>
                  <span class="spin"><RefreshCw size={13} /></span>
                  {desktopUpdate.status && desktopUpdate.status.status === 'downloading' && desktopUpdate.status.percent != null
                    ? `Downloading ${desktopUpdate.status.percent}%…`
                    : 'Downloading…'}
                </button>
              {:else if desktopUpdate.isReady}
                <button class="btn sm primary" onclick={() => desktopUpdate.install()}>
                  <RotateCcw size={13} /> Restart now to update
                </button>
              {:else}
                <button
                  class="btn sm"
                  disabled={desktopUpdate.isChecking}
                  onclick={() => desktopUpdate.check()}
                >
                  <span class={desktopUpdate.isChecking ? 'spin' : ''}><RefreshCw size={13} /></span>
                  {desktopUpdate.isChecking ? 'Checking…' : 'Check for updates'}
                </button>
              {/if}
            </div>
          </div>

          {#if desktopUpdate.status?.status === 'available'}
            <div class="update-banner">
              <div class="update-badge-label">
                <Check size={14} /> Version {desktopUpdate.status.version} is available!
              </div>
              {#if desktopUpdate.status.body}
                <div class="update-notes faint">{desktopUpdate.status.body}</div>
              {/if}
            </div>
          {:else if desktopUpdate.status?.status === 'upToDate'}
            <div class="update-meta faint">
              Coocoo is up to date (checked {new Date(desktopUpdate.status.checkedAt).toLocaleTimeString()}).
            </div>
          {:else if desktopUpdate.status?.status === 'error'}
            <div class="update-error">
              <CircleAlert size={14} /> {desktopUpdate.status.message}
            </div>
          {:else if desktopUpdate.status?.status === 'unsupported'}
            <div class="update-meta faint">
              {desktopUpdate.status.reason}
            </div>
          {/if}
        </div>
      </section>
    {/if}

    <section>
      <h2 class="section-title">Usage limits</h2>
      <div class="card table">
        <p class="muted explain">When no login of a provider has more than this left of its short window (such as 5 hours), the rest is kept for you: scheduled runs, rounds and agents started by other agents wait until the window ends. What you start or write yourself and what already runs goes on.</p>
        {#each onlineHosts as h (h.id)}
          <div class="lr ed">
            <span class="name"><HostDot online={h.online} />{h.name}</span>
            {#if reserve[h.id] === null}
              <span class="faint side">Needs a newer Coocoo there</span>
            {:else if reserve[h.id] !== undefined}
              {@const kept = reserve[h.id]!}
              <label class="lbl side">
                Keep
                <select class="select" value={kept} onchange={(e) => keep(h, Number(e.currentTarget.value))}>
                  {#each RESERVES.includes(kept) ? RESERVES : [...RESERVES, kept].sort((a, b) => a - b) as r (r)}<option value={r}>{r ? `${r} %` : 'Nothing'}</option>{/each}
                </select>
              </label>
            {:else}
              <span class="faint side">Loading…</span>
            {/if}
          </div>
        {:else}
          <div class="lr"><span class="faint">No host is online.</span></div>
        {/each}
      </div>
    </section>

    <section>
      <h2 class="section-title">Refused messages</h2>
      <div class="card table">
        <p class="muted explain">When the safety filter of a model's provider stops a message, which can also happen to harmless work, the agent stands still and you decide. If you like, another model goes on by itself: once, and only when no answer had begun.</p>
        {#each onlineHosts as h (h.id)}
          <div class="lr one"><RefusalSettings host={h} /></div>
        {:else}
          <div class="lr"><span class="faint">No host is online.</span></div>
        {/each}
      </div>
    </section>

    <section>
      <h2 class="section-title">Usage log</h2>
      <div class="card table">
        <p class="muted explain">Records which features and commands are used — locally on each host, never prompt texts or arguments. It feeds the Workflows tab.</p>
        {#each onlineHosts as h (h.id)}
          {@const s = usageLog[h.id]}
          <div class="lr">
            <span class="name"><HostDot online={h.online} />{h.name}</span>
            {#if s}
              <label class="lbl"><span class="switch"><input type="checkbox" checked={s.enabled} onchange={(e) => updateLog(h, { enabled: e.currentTarget.checked })} /></span>Record usage log</label>
              <label class="lbl">
                Keep
                <select class="select" value={s.retentionDays} onchange={(e) => updateLog(h, { retentionDays: Number(e.currentTarget.value) })}>
                  {#each RETENTION as r (r.days)}<option value={r.days}>{r.label}</option>{/each}
                  {#if !RETENTION.some((r) => r.days === s.retentionDays)}<option value={s.retentionDays}>{s.retentionDays} days</option>{/if}
                </select>
              </label>
              <span class="num faint">{bytes(s.bytes)}{#if s.logSince} · since {new Date(s.logSince).toLocaleDateString()}{/if}</span>
              <button class="btn sm danger" disabled={!s.bytes} onclick={() => clearLog(h)}><Trash2 size={13} /> Delete log</button>
            {:else}
              <span class="faint">Loading…</span>
            {/if}
          </div>
        {:else}
          <div class="lr"><span class="faint">No host is online.</span></div>
        {/each}
      </div>
    </section>

    <section>
      <h2 class="section-title">Keyboard</h2>
      <div class="card pad keys">
        <div><span class="kbd">⌘</span><span class="kbd">K</span><span>Command palette</span></div>
        <div><span class="kbd">N</span><span>New agent</span></div>
        <div><span class="kbd">G</span><span class="kbd">O</span><span>Overview</span></div>
        <div><span class="kbd">G</span><span class="kbd">S</span><span>Hosts &amp; settings</span></div>
        <div><span class="kbd">J</span><span class="kbd">K</span><span>Move through the needs-you queue</span></div>
        <div><span class="kbd">Esc</span><span>Close dialog · abort a running agent</span></div>
        <div><span class="kbd">↵</span><span>Send · <span class="kbd">⇧</span><span class="kbd">↵</span> newline</span></div>
      </div>
    </section>

    <p class="about faint">Coocoo UI {__APP_VERSION__} · protocol v{fleet.protocol}</p>
  </div>
</div>

<style>
  .scroll {
    flex: 1;
    overflow-y: auto;
  }
  .page {
    max-width: 980px;
    margin: 0 auto;
    padding: 20px 24px 48px;
    display: flex;
    flex-direction: column;
    gap: 26px;
  }
  h1 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: 600;
    letter-spacing: -0.02em;
  }
  .add {
    margin-left: auto;
    font-weight: 500;
  }
  .table {
    overflow: hidden;
  }
  .tr {
    display: grid;
    grid-template-columns: minmax(180px, 1.4fr) 90px minmax(140px, 1.4fr) 130px 150px 36px;
    align-items: center;
    gap: 12px;
    min-height: 42px;
    padding: 4px 12px;
    font-size: var(--fs-sm);
  }
  .tr + .tr {
    border-top: 1px solid var(--border);
  }
  .th {
    min-height: 32px;
    color: var(--text-3);
    font-size: var(--fs-xs);
    font-weight: 600;
    background: var(--bg-2);
  }
  .name {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    font-weight: 500;
  }
  .name .chip {
    flex: none;
    height: 18px;
  }
  .kind {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--text-2);
  }
  .addr {
    color: var(--text-2);
    font-size: 11.5px;
  }
  .load {
    color: var(--text-2);
    min-width: 0;
  }
  .ver {
    display: flex;
    flex-direction: column;
    font-size: 11px;
    line-height: 1.35;
  }
  .acts {
    display: flex;
    justify-content: flex-end;
  }
  .off .name {
    color: var(--text-2);
  }
  .err {
    color: var(--red);
  }
  .errrow {
    display: block;
    min-height: 0;
    padding: 0 12px 10px 32px;
    border-top: 0 !important;
    font-size: var(--fs-xs);
  }
  .pad {
    padding: 14px 16px;
  }
  .pad p {
    margin: 0 0 10px;
  }
  .pair {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .pair code {
    flex: 1;
    height: 28px;
    padding: 0 10px;
    line-height: 28px;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--bg);
    font-size: 11.5px;
  }
  .hint {
    margin: 10px 0 0 !important;
  }
  .net {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .net p {
    margin: 0;
  }
  .net .hint {
    margin: 0 !important;
  }
  .net .pair .select {
    width: auto;
    max-width: 40%;
    height: 28px;
  }
  .host-pick {
    width: auto;
    height: 26px;
    margin-left: auto;
    font-weight: 400;
  }
  .qr {
    align-self: flex-start;
    width: 220px;
    max-width: 100%;
    padding: 6px;
    border-radius: var(--r);
    background: #fff;
    line-height: 0;
  }
  .qr :global(svg) {
    width: 100%;
    height: auto;
  }
  .small {
    font-size: var(--fs-xs);
  }
  .time {
    width: auto;
    height: 28px;
  }
  .hint-card {
    border: 1px solid var(--line-2);
    border-radius: 10px;
    padding: 10px 14px;
    font-size: 13px;
    color: var(--text-2);
  }
  .hint-card b {
    color: var(--text-1);
  }
  .hint-card ol {
    margin: 6px 0 0 18px;
  }
  .hint-card li {
    margin: 2px 0;
  }
  .ok-line {
    display: flex;
    align-items: center;
    gap: 7px;
    font-size: 13px;
    color: var(--ok, #2f7d46);
  }
  .ok-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--ok, #2f7d46);
  }
  .devices {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding-top: 4px;
    border-top: 1px solid var(--line);
  }
  .sub-title {
    font-size: 11px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--text-3);
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
  }
  .chat {
    color: var(--accent);
  }
  .lbl {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }
  .seg {
    display: flex;
    padding: 2px;
    border-radius: var(--r);
    background: var(--bg-3);
  }
  .seg button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 26px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--text-2);
    font-weight: 500;
    cursor: pointer;
  }
  .seg button.on {
    background: var(--bg);
    color: var(--text);
    box-shadow: 0 0 0 1px var(--border-strong);
  }
  .keys {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
    gap: 10px 20px;
    font-size: var(--fs-sm);
  }
  .keys > div {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .keys > div > span:last-child {
    margin-left: 6px;
    color: var(--text-2);
  }
  .about {
    margin: 0;
    font-size: var(--fs-xs);
    text-align: center;
  }
  .explain {
    margin: 0;
    padding: 12px 16px;
    font-size: var(--fs-sm);
    border-bottom: 1px solid var(--border);
  }
  .lr {
    display: grid;
    grid-template-columns: minmax(140px, 1fr) auto auto minmax(130px, auto) auto;
    align-items: center;
    gap: 16px;
    min-height: 46px;
    padding: 6px 16px;
    font-size: var(--fs-sm);
  }
  .lr + .lr {
    border-top: 1px solid var(--border);
  }
  .lr .select {
    width: auto;
    height: 28px;
  }
  .lr .num {
    text-align: right;
  }
  .lr.ed {
    grid-template-columns: minmax(140px, 1fr) minmax(0, 1.2fr);
  }
  .lr.one {
    grid-template-columns: minmax(0, 1fr);
  }
  .lr.ed .seg,
  .lr.ed .side {
    justify-self: end;
  }
  .lr.ed .input {
    height: 28px;
  }
  .lr + .explain {
    border-top: 1px solid var(--border);
  }
  @media (max-width: 760px) {
    .page {
      padding: 16px 12px 40px;
    }
    .lr {
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 8px 12px;
    }
    .tr {
      grid-template-columns: minmax(0, 1fr) auto 36px;
    }
    .th,
    .addr,
    .load,
    .kind {
      display: none;
    }
    .pair {
      flex-wrap: wrap;
    }
    .pair code {
      flex-basis: 100%;
      order: -1;
    }
    .net .pair .select {
      max-width: 100%;
    }
  }
  .update-card {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .update-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
  }
  .update-info {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .update-title {
    font-weight: 500;
  }
  .update-actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .update-banner {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--accent-subtle);
    border: 1px solid var(--accent);
  }
  .update-badge-label {
    display: flex;
    align-items: center;
    gap: 6px;
    font-weight: 500;
    color: var(--accent);
  }
  .update-notes {
    font-size: var(--fs-xs);
    white-space: pre-wrap;
    max-height: 120px;
    overflow-y: auto;
  }
  .update-meta {
    font-size: var(--fs-xs);
  }
  .update-error {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: var(--fs-xs);
    color: var(--red);
  }
  .spin {
    display: inline-flex;
    animation: spin 0.8s linear infinite;
  }
</style>
