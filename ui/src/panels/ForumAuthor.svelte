<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import { href } from '../lib/router.svelte';
  import { namedRole } from '../lib/status';
  import type { ForumPost } from '../lib/protocol';

  // Who wrote a Forum post, linked to that moment in the agent's chat.
  let { host, post }: { host: string; post: ForumPost } = $props();

  const id = $derived(post.author.agentId);
  const agent = $derived(id ? fleet.agent(host, id) : undefined);
</script>

{#if !id}
  <strong>You</strong>
{:else if agent}
  <a class="ellipsis" href={href({ name: 'agent', host, id, at: post.at })} title="Open its chat at this moment">{fleet.nameOf(agent)}</a>
{:else}
  <span class="ellipsis" title="The agent is deleted">{namedRole(post.author, post.author.projectName).name}</span>
{/if}

<style>
  strong {
    color: var(--text);
    font-weight: 600;
  }
  a {
    max-width: 260px;
    color: var(--accent-text);
  }
</style>
