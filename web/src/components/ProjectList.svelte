<script lang="ts">
  import Icon from './Icon.svelte';
  import { app, createProject, selectProject, fail, loadProjects } from '../lib/store.svelte';
  import { t, pages } from '../lib/i18n.svelte';
  import { api } from '../lib/api';

  let { onPicked }: { onPicked?: () => void } = $props();

  let creating = $state(false);
  let name = $state('');
  let editing = $state<string | null>(null);
  let editName = $state('');
  let input = $state<HTMLInputElement>();

  function defaultName() {
    const d = new Date();
    return t('projects.defaultName', {
      date: d.toLocaleDateString(undefined, { day: '2-digit', month: '2-digit' }) +
        ' ' + d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' }),
    });
  }

  async function startCreate() {
    creating = true;
    name = '';
    await Promise.resolve();
    input?.focus();
  }

  async function submit(e: Event) {
    e.preventDefault();
    const n = name.trim() || defaultName();
    creating = false;
    await createProject(n);
    onPicked?.();
  }

  async function pick(id: string) {
    if (editing) return;
    await selectProject(id);
    onPicked?.();
  }

  function startRename(id: string, current: string) {
    editing = id;
    editName = current;
  }

  async function rename(e: Event) {
    e.preventDefault();
    const id = editing;
    editing = null;
    if (!id || !editName.trim()) return;
    try {
      await api.updateProject(id, { name: editName.trim() });
      await loadProjects();
      if (app.project?.id === id) app.project.name = editName.trim();
    } catch (err) {
      fail(err);
    }
  }

  async function remove(id: string, n: string) {
    if (!confirm(t('projects.deleteConfirm', { name: n }))) return;
    try {
      await api.deleteProject(id);
      app.projects = app.projects.filter((p) => p.id !== id);
      if (app.project?.id === id) app.project = null;
    } catch (err) {
      fail(err);
    }
  }

  function autofocus(node: HTMLInputElement) {
    node.focus();
    node.select();
  }
</script>

<aside class="side">
  <div class="head">
    <h2>{t('projects.title')}</h2>
    <button class="btn sm primary" onclick={startCreate}>
      <Icon name="plus" size={16} />
      {t('projects.new')}
    </button>
  </div>

  {#if creating}
    <form class="create" onsubmit={submit}>
      <input
        bind:this={input}
        bind:value={name}
        placeholder={t('projects.newPlaceholder')}
        onkeydown={(e) => e.key === 'Escape' && (creating = false)}
      />
      <button class="btn sm primary" type="submit">{t('projects.create')}</button>
    </form>
  {/if}

  <ul class="list">
    {#each app.projects as p (p.id)}
      {@const active = app.status?.active_project === p.id}
      <li>
        <div
          class="item"
          class:active
          role="button"
          tabindex="0"
          onclick={() => pick(p.id)}
          onkeydown={(e) => (e.key === 'Enter') && pick(p.id)}
        >
          <div class="cover">
            {#if p.cover}
              <img src={p.cover} alt="" loading="lazy" />
            {:else}
              <Icon name={p.profile.layout === 'spread' ? 'book' : 'page'} size={20} />
            {/if}
          </div>
          <div class="meta">
            {#if editing === p.id}
              <form onsubmit={rename}>
                <input
                  class="rename"
                  bind:value={editName}
                  use:autofocus
                  onblur={rename}
                  onclick={(e) => e.stopPropagation()}
                  onkeydown={(e) => { e.stopPropagation(); if (e.key === 'Escape') editing = null; }}
                />
              </form>
            {:else}
              <div class="title" title={p.name}>{p.name}</div>
            {/if}
            <div class="sub">
              {pages(p.page_count)}
              {#if active}<span class="badge"><Icon name="pedal" size={12} />{t('projects.active')}</span>{/if}
            </div>
          </div>
          <div class="actions">
            <button
              class="btn ghost sm icon"
              title={t('projects.rename')}
              onclick={(e) => { e.stopPropagation(); startRename(p.id, p.name); }}
            ><Icon name="edit" size={15} /></button>
            <button
              class="btn ghost sm icon danger"
              title={t('projects.delete')}
              onclick={(e) => { e.stopPropagation(); remove(p.id, p.name); }}
            ><Icon name="trash" size={15} /></button>
          </div>
        </div>
      </li>
    {:else}
      <li class="empty">
        <Icon name="folder" size={28} stroke={1.4} />
        <p>{t('projects.empty')}</p>
      </li>
    {/each}
  </ul>
</aside>

<style>
  .side {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
    background: var(--bg-elev);
    border-right: 1px solid var(--line);
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 16px 14px 10px 16px;
  }
  h2 { margin: 0; font-size: 12px; text-transform: uppercase; letter-spacing: 0.08em; color: var(--text-faint); font-weight: 600; }
  .create { display: flex; gap: 6px; padding: 0 12px 10px; animation: pop 0.18s var(--ease); }
  .create input { flex: 1; min-width: 0; }
  .list { list-style: none; margin: 0; padding: 4px 8px 16px; overflow-y: auto; flex: 1; }
  .item {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 8px;
    border-radius: var(--radius);
    cursor: pointer;
    border: 1px solid transparent;
    transition: background 0.15s, border-color 0.15s;
    position: relative;
  }
  .item:hover { background: var(--bg-hover); }
  .item.active { background: var(--accent-soft); border-color: color-mix(in srgb, var(--accent) 35%, transparent); }
  .cover {
    width: 40px;
    height: 52px;
    border-radius: 6px;
    background: var(--bg-elev-2);
    border: 1px solid var(--line);
    display: grid;
    place-items: center;
    color: var(--text-faint);
    overflow: hidden;
    flex: none;
  }
  .cover img { width: 100%; height: 100%; object-fit: cover; }
  .meta { flex: 1; min-width: 0; }
  .title { font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  /* wraps the badge onto its own line instead of cutting it off */
  .sub { font-size: 12px; color: var(--text-dim); display: flex; flex-wrap: wrap; align-items: center; gap: 2px 8px; margin-top: 2px; white-space: nowrap; }
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    color: var(--accent);
    font-weight: 600;
    font-size: 11px;
  }
  .rename { width: 100%; padding: 4px 6px; }
  .actions { display: flex; gap: 2px; opacity: 0; transition: opacity 0.15s; }
  .item:hover .actions, .item:focus-within .actions { opacity: 1; }
  @media (hover: none) { .actions { opacity: 1; } }
  .empty { text-align: center; color: var(--text-faint); padding: 32px 12px; }
  .empty p { margin: 8px 0 0; }
</style>
