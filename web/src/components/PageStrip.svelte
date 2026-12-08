<script lang="ts">
  import Icon from './Icon.svelte';
  import { app, deletePage, rollback, upsertPage } from '../lib/store.svelte';
  import { t } from '../lib/i18n.svelte';
  import { api, withRev } from '../lib/api';
  import type { Page } from '../lib/types';

  const warnLabel = (w: string) =>
    w === 'blurry'
      ? t('warn.blurryShort')
      : w === 'duplicate'
        ? t('warn.duplicateShort')
        : w === 'layout'
          ? t('warn.layoutShort')
          : w;

  async function fixLayout(page: Page) {
    const id = app.project?.id;
    if (!id) return;
    try {
      await api.setLayout(id, page.id, page.side ? 'single' : 'spread');
    } catch (e) {
      rollback(e);
    }
  }

  let { onOpen }: { onOpen: (index: number) => void } = $props();

  const p = $derived(app.project);
  let scroller = $state<HTMLDivElement>();
  let dragId = $state<string | null>(null);
  let overId = $state<string | null>(null);
  let overAfter = $state(false);

  // Keep the newest page in view when pages are appended.
  let lastLen = 0;
  $effect(() => {
    const n = p?.pages.length ?? 0;
    if (n > lastLen && scroller) {
      const s = scroller;
      requestAnimationFrame(() => s.scrollTo({ top: s.scrollHeight, behavior: 'smooth' }));
    }
    lastLen = n;
  });

  async function rotate(page: Page) {
    if (!p) return;
    const projId = p.id;
    const rotation = ((page.rotation + 90) % 360) as Page['rotation'];
    page.rotation = rotation;
    page.state = 'processing';
    try {
      const np = await api.updatePage(projId, page.id, { rotation });
      if (app.project?.id === projId) upsertPage(np);
    } catch (e) {
      rollback(e);
    }
  }

  function remove(page: Page) {
    if (p) deletePage(p.id, page.id);
  }

  function reshoot(page: Page) {
    app.replaceTarget = app.replaceTarget === page.id ? null : page.id;
  }

  // ---- drag & drop reorder ----
  function onDragStart(e: DragEvent, page: Page) {
    dragId = page.id;
    e.dataTransfer?.setData('text/plain', page.id);
    if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
  }
  function onDragOver(e: DragEvent, page: Page) {
    if (!dragId) return;
    e.preventDefault();
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    overId = page.id;
    overAfter = e.clientX > r.left + r.width / 2;
  }
  async function onDrop(e: DragEvent) {
    e.preventDefault();
    if (!p || !dragId || !overId || dragId === overId) return reset();
    const order = p.pages.map((x) => x.id).filter((id) => id !== dragId);
    let at = order.indexOf(overId);
    if (overAfter) at++;
    order.splice(at, 0, dragId);
    const byId = new Map(p.pages.map((x) => [x.id, x]));
    p.pages = order.map((id) => byId.get(id)!);
    reset();
    try {
      await api.updateProject(p.id, { order });
    } catch (err) {
      rollback(err);
    }
  }
  function reset() {
    dragId = overId = null;
  }
</script>

<section class="strip">
  <div class="head">
    <h2>{t('pages.title')}</h2>
    {#if p}<span class="faint mono">{p.pages.length}</span>{/if}
  </div>

  <div class="grid" bind:this={scroller} role="list" ondragend={reset}>
    {#if p}
      {#each p.pages as page, i (page.id)}
        <div
          class="tile"
          class:dragging={dragId === page.id}
          class:over-before={overId === page.id && !overAfter && dragId !== page.id}
          class:over-after={overId === page.id && overAfter && dragId !== page.id}
          class:armed={app.replaceTarget === page.id}
          role="listitem"
          draggable="true"
          ondragstart={(e) => onDragStart(e, page)}
          ondragover={(e) => onDragOver(e, page)}
          ondrop={onDrop}
        >
          <button class="thumb" onclick={() => onOpen(i)} aria-label={t('viewer.page', { n: i + 1, total: p.pages.length })}>
            {#if page.state === 'ready' && page.thumb}
              <img src={withRev(page.thumb, page.rev)} alt="" loading="lazy" draggable="false" />
            {:else if page.state === 'error'}
              <div class="err"><Icon name="alert" size={22} /><span>{t('pages.error')}</span></div>
            {:else}
              <div class="shimmer"></div>
            {/if}
          </button>
          {#if page.warnings?.includes('layout')}
            <!-- one click: process the shot the other way (Page <-> Book) -->
            <button class="warn fix" title={page.side ? t('warn.asSingle') : t('warn.asSpread')}
              onclick={() => fixLayout(page)}>
              <Icon name="alert" size={13} />{page.side ? t('warn.asSingleShort') : t('warn.asSpreadShort')}
            </button>
          {:else if page.warnings?.length}
            <span class="warn" title={page.warnings.map(warnLabel).join(' · ')}>
              <Icon name="alert" size={13} />{warnLabel(page.warnings[0])}
            </span>
          {/if}
          <div class="foot">
            <span class="num mono">{i + 1}</span>
            {#if page.side}<span class="side">{page.side === 'left' ? t('pages.left') : t('pages.right')}</span>{/if}
            {#if page.state === 'processing'}<span class="spin" title={t('pages.processing')}></span>{/if}
          </div>
          <div class="hover">
            <button class="mini" title={t('pages.rotate')} onclick={() => rotate(page)}><Icon name="rotate" size={14} /></button>
            <button class="mini" title={t('pages.reshoot')} class:on={app.replaceTarget === page.id} onclick={() => reshoot(page)}><Icon name="camera" size={14} /></button>
            <button class="mini danger" title={t('pages.delete')} onclick={() => remove(page)}><Icon name="trash" size={14} /></button>
          </div>
        </div>
      {:else}
        <div class="empty">
          <Icon name="page" size={28} stroke={1.4} />
          <p>{t('pages.empty')}</p>
        </div>
      {/each}
    {/if}
  </div>
</section>

<style>
  .strip {
    display: flex;
    flex-direction: column;
    min-height: 0;
    height: 100%;
    background: var(--bg-elev);
    border-left: 1px solid var(--line);
  }
  .head { display: flex; align-items: center; justify-content: space-between; padding: 16px 16px 10px; }
  h2 { margin: 0; font-size: 12px; text-transform: uppercase; letter-spacing: 0.08em; color: var(--text-faint); font-weight: 600; }
  .grid {
    flex: 1;
    overflow-y: auto;
    padding: 4px 12px 16px;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(112px, 1fr));
    gap: 14px 12px;
    align-content: start;
  }
  .tile { position: relative; transition: opacity 0.15s, transform 0.15s; animation: pop 0.25s var(--ease); }
  .tile.dragging { opacity: 0.35; }
  .warn {
    position: absolute; left: 6px; top: 6px; z-index: 2;
    display: inline-flex; align-items: center; gap: 3px;
    padding: 2px 6px; border-radius: 999px;
    background: var(--accent); color: #1a1200; font-size: 11px; font-weight: 700;
    box-shadow: 0 2px 8px rgba(0,0,0,0.3); pointer-events: none;
  }
  .warn.fix { pointer-events: auto; border: 0; cursor: pointer; }
  .warn.fix:hover { filter: brightness(1.1); }
  .tile.over-before::before, .tile.over-after::after {
    content: '';
    position: absolute;
    top: 0;
    bottom: 22px;
    width: 3px;
    border-radius: 2px;
    background: var(--accent);
  }
  .tile.over-before::before { left: -8px; }
  .tile.over-after::after { right: -8px; }
  .thumb {
    display: block;
    width: 100%;
    aspect-ratio: 1 / 1.414;
    border-radius: 8px;
    overflow: hidden;
    background: var(--bg-elev-2);
    border: 1px solid var(--line);
    transition: border-color 0.15s, box-shadow 0.15s;
  }
  .tile:hover .thumb { border-color: var(--line-strong); box-shadow: 0 6px 20px rgba(0,0,0,0.25); }
  .tile.armed .thumb { border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }
  .thumb img { width: 100%; height: 100%; object-fit: contain; background: #fff; display: block; }
  .shimmer {
    width: 100%;
    height: 100%;
    background: linear-gradient(100deg, var(--bg-elev-2) 30%, var(--bg-hover) 50%, var(--bg-elev-2) 70%);
    background-size: 200% 100%;
    animation: shimmer 1.3s linear infinite;
  }
  .err {
    height: 100%;
    display: grid;
    place-items: center;
    align-content: center;
    gap: 6px;
    color: var(--danger);
    background: var(--danger-soft);
    font-size: 12px;
    font-weight: 600;
  }
  .foot { display: flex; align-items: center; gap: 6px; height: 22px; padding: 0 2px; font-size: 12px; color: var(--text-dim); }
  .side { font-size: 10px; font-weight: 700; padding: 1px 5px; border-radius: 4px; background: var(--bg-hover); color: var(--text-dim); }
  .spin {
    width: 10px;
    height: 10px;
    border-radius: 50%;
    border: 2px solid var(--line-strong);
    border-top-color: var(--accent);
    animation: spin 0.8s linear infinite;
    margin-left: auto;
  }
  .hover {
    position: absolute;
    top: 6px;
    right: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    opacity: 0;
    transform: translateX(4px);
    transition: opacity 0.15s, transform 0.15s;
  }
  .tile:hover .hover, .tile:focus-within .hover { opacity: 1; transform: none; }
  @media (hover: none) { .hover { opacity: 1; transform: none; } }
  .mini {
    width: 26px;
    height: 26px;
    border-radius: 7px;
    display: grid;
    place-items: center;
    background: rgba(12, 14, 18, 0.78);
    color: #fff;
    backdrop-filter: blur(6px);
    transition: background 0.15s;
  }
  .mini:hover { background: rgba(12, 14, 18, 0.95); }
  .mini.on { background: var(--accent); color: var(--accent-ink); }
  .mini.danger:hover { background: var(--danger); }
  .empty { grid-column: 1 / -1; text-align: center; color: var(--text-faint); padding: 32px 12px; }
  .empty p { margin: 8px 0 0; }
</style>
