<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { fleet } from '../lib/fleet.svelte';
  import { dateTime } from '../lib/format';
  import { now } from '../lib/clock.svelte';
  import { ui } from '../lib/ui.svelte';
  import { track } from '../lib/track';
  import { ArrowUp, Settings, TriangleAlert } from '../lib/icons';
  import type { ImproverFeed, ImproverPost } from '../lib/protocol';
  import ImproverBar from '../improver/ImproverBar.svelte';
  import ImproverOrders from '../improver/ImproverOrders.svelte';
  import Post from '../improver/ImproverPost.svelte';

  // The Improver's feed: what it noticed and achieved, and what the user makes of it. Read from the
  // host it is on, else from another one's copy; it moves on by itself when that changes.
  const PAGE = 40;
  const WEEK = 7 * 86_400_000;

  const host = $derived(fleet.improverFeedHost);
  const role = $derived(fleet.improverRoles[0]);
  const moving = $derived(Object.values(fleet.improvers).find((s) => s.moving?.state === 'paused')?.moving);

  let feed = $state<ImproverFeed>();
  /** The host `feed` is of. */
  let source = $state('');
  let error = $state('');
  let limit = $state(PAGE);
  let until = $state<string>();
  /** Older than a week is shown on demand: the feed has an end. */
  let older = $state(false);
  let problems = $state<Record<string, string>>({});
  /** The post whose rule is being decided. */
  let deciding = $state('');
  /** Posts that came in above what the user reads. */
  let above = $state<string[]>([]);
  let scroller = $state<HTMLDivElement>();
  let orders = $state<ImproverOrders>();

  const posts = $derived(feed?.posts ?? []);
  const weekAgo = $derived(now.value - WEEK);
  const recent = $derived(posts.filter((p) => p.at >= weekAgo));
  const earlier = $derived(posts.filter((p) => p.at < weekAgo));
  const newCount = $derived(feed?.new.length ?? 0);

  const blocked = $derived.by(() => {
    if (fleet.conn !== 'open') return 'There is no connection.';
    if (moving) return `The Improver is on its way to ${moving.hostName} and pauses until it is there.`;
    if (!role) return 'The Improver is off, so nobody would carry it out.';
    if (feed?.copy || !fleet.host(role.hostId)?.online) return `The Improver's host, ${role.hostName}, cannot be reached.`;
    return '';
  });
  /** Reactions need its host, not that it is on. */
  const fixed = $derived(fleet.conn !== 'open' || !!moving || !!feed?.copy);

  // ─── loading ──

  let request = 0;
  $effect(() => {
    void fleet.improverChanges;
    const [h, params] = [host, { limit, until }];
    if (!h || fleet.conn !== 'open') return;
    // Several changes in a row are one.
    const timer = setTimeout(() => void load(h, params), untrack(() => (source === h ? 150 : 0)));
    return () => clearTimeout(timer);
  });

  async function load(h: string, params: { limit: number; until?: string }) {
    const mine = ++request;
    try {
      const next = await fleet.call('improver.feed', params, h);
      if (mine !== request) return;
      const known = new Set(feed?.posts.map((p) => p.id));
      const hold = anchor();
      if (known.size && hold) above = [...above, ...next.posts.filter((p) => !known.has(p.id) && p.at > feed!.posts[0].at).map((p) => p.id)];
      [feed, source, error] = [next, h, ''];
      await tick();
      hold?.();
      see();
    } catch (err) {
      if (mine === request) error = err instanceof Error ? err.message : String(err);
    }
  }

  /** Keeps the topmost visible post where it is when others come in above it. */
  function anchor(): (() => void) | undefined {
    const box = scroller;
    if (!box || box.scrollTop < 8) return;
    const top = box.getBoundingClientRect().top;
    const el = [...box.querySelectorAll<HTMLElement>('article')].find((a) => a.getBoundingClientRect().bottom > top);
    if (!el) return;
    const before = el.getBoundingClientRect().top;
    return () => {
      if (el.isConnected) box.scrollTop += el.getBoundingClientRect().top - before;
    };
  }

  /** Tells the host what the user has on the screen now; that counts for all devices. */
  function see() {
    if (!feed || feed.copy || !source || document.visibilityState !== 'visible') return;
    const shown = older ? posts : recent;
    const ids = shown.filter((p) => !p.seenAt && !above.includes(p.id)).map((p) => p.id);
    fleet.call('improver.seen', { ids }, source).catch(() => {});
  }

  function onscroll() {
    if (!above.length || !scroller) return;
    const top = scroller.getBoundingClientRect().top;
    const left = above.filter((id) => (document.getElementById(`post-${id}`)?.getBoundingClientRect().bottom ?? Infinity) < top);
    if (left.length === above.length) return;
    above = left;
    see();
  }

  // Coming back to the page looks again.
  $effect(() => {
    const back = () => document.visibilityState === 'visible' && fleet.improverChanges++;
    document.addEventListener('visibilitychange', back);
    return () => document.removeEventListener('visibilitychange', back);
  });

  // ─── what the user does ──

  async function react(post: ImproverPost, reaction: 'more' | 'less') {
    const before = post.reaction;
    const next = before === reaction ? undefined : reaction;
    post.reaction = next;
    delete problems[post.id];
    track('improver.react', { meta: { reaction: next ?? 'none' } });
    try {
      await fleet.call('improver.react', { postId: post.id, reaction: next ?? null }, source);
    } catch (err) {
      post.reaction = before;
      problems[post.id] = `Not saved: ${err instanceof Error ? err.message : err}`;
    }
  }

  async function decide(post: ImproverPost, accept: boolean) {
    if (deciding) return;
    deciding = post.id;
    delete problems[post.id];
    try {
      post.rule = (await fleet.call('improver.rule', { postId: post.id, accept }, source)).rule;
    } catch (err) {
      problems[post.id] = `Not saved: ${err instanceof Error ? err.message : err}`;
    } finally {
      deciding = '';
    }
  }

  const titleOf = (id: string) => (posts.find((p) => p.id === id) ?? feed?.earlier.find((p) => p.id === id))?.title;
  function continued(p: ImproverPost) {
    const title = p.follows && titleOf(p.follows);
    return title ? { id: p.follows!, title } : undefined;
  }

  async function show(id: string) {
    const loaded = posts.find((p) => p.id === id);
    if (!loaded || loaded.at < weekAgo) older = true;
    if (!loaded && source) {
      until = id;
      await load(source, { limit, until: id });
    }
    await tick();
    const el = document.getElementById(`post-${id}`);
    el?.scrollIntoView({ block: 'start' });
    el?.querySelector('h3')?.focus({ preventScroll: true });
  }

  function showOlder() {
    if (older) limit += PAGE;
    older = true;
    void tick().then(see);
  }

  const midnight = (at: number) => new Date(at).setHours(0, 0, 0, 0);
  function dayName(at: number): string {
    const days = Math.round((midnight(now.value) - midnight(at)) / 86_400_000);
    if (days === 0) return 'Today';
    if (days === 1) return 'Yesterday';
    return new Date(at).toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long' });
  }
  function byDay(list: ImproverPost[]) {
    const days: { day: number; posts: ImproverPost[] }[] = [];
    for (const p of list) {
      const day = midnight(p.at);
      if (days.at(-1)?.day === day) days.at(-1)!.posts.push(p);
      else days.push({ day, posts: [p] });
    }
    return days;
  }
</script>

{#snippet days(list: ImproverPost[])}
  {#each byDay(list) as { day, posts } (day)}
    <h2 class="day">{dayName(day)}</h2>
    {#each posts as p (p.id)}
      <Post
        post={p}
        isNew={!!feed?.new.includes(p.id)}
        earlier={continued(p)}
        problem={problems[p.id]}
        onearlier={show}
        onreact={fixed ? undefined : (r) => react(p, r)}
        onrule={fixed ? undefined : (accept) => decide(p, accept)}
        deciding={!!deciding}
        onorder={() => orders?.about(p)}
      />
    {/each}
  {/each}
{/snippet}

<div class="feed">
<div class="scroll" bind:this={scroller} {onscroll}>
  <div class="page">
    <header>
      <div class="grow">
        <h1>Improver</h1>
        <p class="faint">
          {#if !feed}What it notices and improves
          {:else if newCount}{newCount} new post{newCount === 1 ? '' : 's'}{feed.since ? ` since ${dateTime(feed.since)}` : ''}
          {:else if feed.since}Nothing new since {dateTime(feed.since)}
          {:else}What it notices and improves{/if}
        </p>
      </div>
      <button class="btn sm" type="button" onclick={() => (ui.dialog = { kind: 'improver' })}><Settings size={13} /> Config</button>
    </header>

    {#if feed?.copy}
      <div class="note warn">
        <TriangleAlert size={14} />
        <span>{feed.copy.hostName} cannot be reached. This is the copy on {fleet.host(source)?.name ?? source} from {dateTime(feed.copy.at)}; the latest posts may be missing. In Config another host can take over.</span>
      </div>
    {:else if moving}
      <div class="note warn"><TriangleAlert size={14} /><span>The Improver is on its way to {moving.hostName} and pauses until it is there.</span></div>
    {:else if !role}
      <div class="note"><span>The Improver is off. What it wrote stays here; you switch it on in Config.</span></div>
    {/if}

    {#if host}
      <ImproverBar {host} />
    {/if}

    {#if feed}
      <ImproverOrders bind:this={orders} host={source} orders={feed.orders} more={feed.moreOrders} {blocked} title={titleOf} onpost={show} />
      {#if error}<p class="problem" role="alert">Could not load the latest state: {error}</p>{/if}

      {#if !posts.length}
        <p class="empty">No posts yet. When there is something to tell, it stands here.</p>
      {:else}
        {@render days(recent)}
        <div class="end">
          <b>You are up to date</b>
          <span class="faint">{recent.length ? 'That was the last 7 days.' : 'There was nothing to tell in the last 7 days.'}</span>
        </div>
        {#if older}{@render days(earlier)}{/if}
        {#if feed.older || (!older && earlier.length)}
          <button class="btn older" type="button" onclick={showOlder}>Show earlier posts</button>
        {:else if older}
          <p class="empty">That was the first post.</p>
        {/if}
      {/if}
    {:else if error}
      <p class="problem" role="alert">Could not load the feed: {error}</p>
    {:else if host}
      <div class="empty"><span class="spinner"></span></div>
    {:else if role}
      <p class="empty">{role.hostName}, where the Improver runs, cannot be reached, and no host here has a copy of its feed.</p>
    {:else}
      <p class="empty">Nothing here yet: switch the Improver on in Config.</p>
    {/if}
  </div>
</div>
{#if above.length}
  <button class="btn primary jump" type="button" onclick={() => scroller?.scrollTo({ top: 0, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' })}>
    <ArrowUp size={13} /> {above.length} new post{above.length === 1 ? '' : 's'}
  </button>
{/if}
</div>

<style>
  .feed {
    position: relative;
    display: flex;
    flex: 1;
    min-height: 0;
  }
  .scroll {
    flex: 1;
    overflow-y: auto;
    /* `anchor` does it, also where the browser cannot (Safari). */
    overflow-anchor: none;
  }
  .page {
    display: flex;
    flex-direction: column;
    gap: 14px;
    max-width: 660px;
    margin: 0 auto;
    padding: 20px 24px 64px;
  }
  header {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  h1 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: 600;
    letter-spacing: -0.02em;
  }
  p {
    margin: 2px 0 0;
  }
  .day {
    margin: 10px 0 -4px;
    color: var(--text-2);
    font-size: var(--fs-sm);
    font-weight: 600;
  }
  .note {
    display: flex;
    gap: 8px;
    padding: 9px 12px;
    border-radius: var(--r);
    background: var(--bg-2);
    font-size: var(--fs-sm);
  }
  .note.warn {
    background: var(--amber-soft);
  }
  .note :global(svg) {
    flex: none;
    margin-top: 2px;
    color: var(--amber);
  }
  .end {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 2px;
    padding: 22px 0 10px;
    text-align: center;
  }
  .empty {
    padding: 18px 0;
    color: var(--text-2);
    text-align: center;
  }
  .older {
    align-self: center;
  }
  .problem {
    color: var(--red);
    font-size: var(--fs-sm);
  }
  .jump {
    position: absolute;
    top: 12px;
    left: 50%;
    transform: translateX(-50%);
    border-radius: 99px;
    box-shadow: var(--shadow-pop);
  }
  @media (max-width: 640px) {
    .page {
      padding: 14px 10px 48px;
      gap: 12px;
    }
    .older {
      height: 38px;
    }
  }
</style>
