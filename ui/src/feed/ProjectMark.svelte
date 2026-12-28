<script lang="ts">
  import { fleet } from '../lib/fleet.svelte';
  import type { Project } from '../lib/protocol';
  import { FolderGit2 } from '../lib/icons';
  import PersonaAvatar from '../components/PersonaAvatar.svelte';

  let { project, size = 16 }: { project: Project | undefined; size?: number } = $props();
  const icon = $derived(project && !project.persona ? fleet.projectIcon(project) : undefined);
</script>

{#if project?.persona}<PersonaAvatar {project} />
{:else if icon}<img src={icon} alt="" style:width="{size}px" style:height="{size}px" />
{:else}<FolderGit2 {size} />{/if}

<style>
  img {
    flex: none;
    border-radius: 22%;
    object-fit: contain;
  }
</style>
