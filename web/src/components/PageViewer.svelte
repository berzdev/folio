<script lang="ts">
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import CropEditor from './CropEditor.svelte';
  import { app, fail, deletePage, upsertPage } from '../lib/store.svelte';
  import { t } from '../lib/i18n.svelte';
  import { api, withRev } from '../lib/api';
  import type { Corners, Page } from '../lib/types';

  let { index = $bindable(), onClose }: { index: number; onClose: () => void } = $props();

  const proj = $derived(app.project);
  const total = $derived(proj?.pages.length ?? 0);
  const page = $derived(proj?.pages[index] ?? null);

  let showRaw = $state(false);
  let cropping = $state(false);
  let corners = $state<Corners>(defaultCorners());

  // Close if the page disappears; clamp index when pages shrink.
  $effect(() => {
    if (!proj || total === 0) onClose();
    else if (index >= total) index = total - 1;
  });

  function defaultCorners(): Corners {
    return [[0.06, 0.06], [0.94, 0.06], [0.94, 0.94], [0.06, 0.94]];
  }

  function go(d: number) {
    if (!total) return;
    index = (index + d + total) % total;
    cropping = false;
  }

  // `page` follows `index`, which may change while a request is in flight (R then →):
  // capture ids before awaiting and apply the answer by id.
  async function update(fn: (projId: string, pageId: string) => Promise<Page>) {
    if (!proj || !page) return;
    const projId = proj.id;
    try {
      const np = await fn(projId, page.id);
      if (app.project?.id === projId) upsertPage(np);
    } catch (e) {
      fail(e);
    }
  }

  function rotate() {
    if (!page) return;
    const rotation = ((page.rotation + 90) % 360) as Page['rotation'];
    return update((p, id) => api.updatePage(p, id, { rotation }));
  }

  function remove() {
    if (proj && page) deletePage(proj.id, page.id);
  }

  function reshoot() {
    if (!page) return;
    app.replaceTarget = page.id;
    onClose();
  }

  function startCrop() {
    if (!page) return;
    corners = (page.corners ?? page.detected_corners ?? defaultCorners()).map((p) => [...p]) as Corners;
    cropping = true;
  }

  function applyCrop(c: Corners | null) {
    cropping = false;
    return update((p, id) => api.updatePage(p, id, { corners: c }));
  }

  function reprocess() {
    return update((p, id) => api.reprocess(p, id));
  }

  function onKey(e: KeyboardEvent) {
    if (e.defaultPrevented) return; // e.g. Esc already closed the help dialog on top
    if (e.target instanceof Element && e.target.closest('input, textarea, select')) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      if (cropping) cropping = false;
      else onClose();
    } else if (cropping) {
      if (e.key === 'Enter') applyCrop(corners);
    } else if (e.key === 'ArrowLeft') go(-1);
    else if (e.key === 'ArrowRight') go(1);
    else if (e.key === 'r' || e.key === 'R') rotate();
    else if (e.key === ' ' ) { e.preventDefault(); showRaw = !showRaw; }
    else return;
    e.stopImmediatePropagation();
  }

  const imgSrc = $derived(
    page ? (showRaw ? page.raw : (withRev(page.image, page.rev) ?? page.raw)) : '',
  );
</script>

<svelte:window onkeydown={onKey} />

<Modal variant="full" {onClose}>
  {#if page && proj}
    <div class="viewer">
      <div class="bar">
        <div class="left">
          <button class="btn ghost icon" onclick={() => go(-1)} aria-label={t('viewer.prev')}><Icon name="chevronLeft" /></button>
          <span class="pos mono">{t('viewer.page', { n: index + 1, total })}</span>
          <button class="btn ghost icon" onclick={() => go(1)} aria-label={t('viewer.next')}><Icon name="chevronRight" /></button>
          {#if page.side}<span class="side">{page.side === 'left' ? t('pages.left') : t('pages.right')}</span>{/if}
        </div>
        <div class="mid">
          {#if !cropping}
            <div class="seg">
              <button class:on={showRaw} onclick={() => (showRaw = true)}>{t('viewer.before')}</button>
              <button class:on={!showRaw} onclick={() => (showRaw = false)}>{t('viewer.after')}</button>
            </div>
          {:else}
            <span class="muted">{t('viewer.cropHint')}</span>
          {/if}
        </div>
        <div class="right">
          {#if cropping}
            <button class="btn ghost" onclick={() => (cropping = false)}>{t('viewer.cropCancel')}</button>
            <button class="btn" onclick={() => applyCrop(null)}><Icon name="wand" size={16} />{t('viewer.cropAuto')}</button>
            <button class="btn primary" onclick={() => applyCrop(corners)}><Icon name="check" size={16} />{t('viewer.cropApply')}</button>
          {:else}
            <button class="btn ghost icon" title={t('viewer.crop')} onclick={startCrop}><Icon name="crop" /></button>
            <button class="btn ghost icon" title={t('pages.rotate') + ' (R)'} onclick={rotate}><Icon name="rotate" /></button>
            <button class="btn ghost icon" title={t('viewer.reprocess')} onclick={reprocess}><Icon name="sparkle" /></button>
            <button class="btn ghost icon" title={t('pages.reshoot')} onclick={reshoot}><Icon name="reshoot" /></button>
            <button class="btn ghost icon danger" title={t('pages.delete')} onclick={remove}><Icon name="trash" /></button>
            <span class="sep"></span>
            <button class="btn ghost icon" title={t('viewer.close') + ' (Esc)'} onclick={onClose}><Icon name="x" /></button>
          {/if}
        </div>
      </div>

      <div class="stage">
        {#if cropping}
          <CropEditor src={page.raw} bind:corners />
        {:else if page.state === 'processing' && !showRaw}
          <div class="state"><span class="spinner"></span><p>{t('pages.processing')}</p></div>
        {:else if page.state === 'error' && !showRaw}
          <div class="state err"><Icon name="alert" size={28} /><p>{page.error ?? t('pages.error')}</p>
            <button class="btn" onclick={reprocess}>{t('common.retry')}</button></div>
        {:else}
          {#key imgSrc}
            <img class="page" class:paper={!showRaw} src={imgSrc} alt="" />
          {/key}
        {/if}
      </div>
      {#if !cropping && page.width}
        <div class="info mono">{page.width} × {page.height} px</div>
      {/if}
    </div>
  {/if}
</Modal>

<style>
  .viewer { height: 100%; display: flex; flex-direction: column; color: #e9ecf2; }
  .bar {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 12px;
    padding: 10px 14px;
  }
  .bar .btn.ghost { color: #e9ecf2; }
  .bar .btn.ghost:hover { background: rgba(255,255,255,0.08); }
  .left, .right { display: flex; align-items: center; gap: 4px; }
  .right { justify-content: flex-end; }
  .pos { font-size: 13px; color: #b8c0d0; padding: 0 6px; }
  .side { font-size: 11px; font-weight: 700; padding: 2px 6px; border-radius: 4px; background: rgba(255,255,255,0.1); }
  .sep { width: 1px; height: 22px; background: rgba(255,255,255,0.15); margin: 0 6px; }
  .stage { flex: 1; min-height: 0; padding: 8px 24px 16px; display: grid; place-items: center; }
  .page { max-width: 100%; max-height: 100%; object-fit: contain; border-radius: 4px; animation: fade 0.2s ease-out; }
  .page.paper { box-shadow: 0 20px 60px rgba(0,0,0,0.6); background: #fff; }
  @keyframes fade { from { opacity: 0.3; } }
  .state { display: grid; justify-items: center; gap: 10px; color: #b8c0d0; }
  .state.err { color: var(--danger); }
  .spinner {
    width: 30px; height: 30px; border-radius: 50%;
    border: 3px solid rgba(255,255,255,0.15); border-top-color: var(--accent);
    animation: spin 0.8s linear infinite;
  }
  .info { text-align: center; color: #7c8598; padding-bottom: 10px; }
  .mid .seg { background: rgba(255,255,255,0.06); border-color: rgba(255,255,255,0.1); }
  .mid .seg button { color: #b8c0d0; }
  .mid .seg button.on { background: rgba(255,255,255,0.14); color: #fff; }
  @media (max-width: 760px) {
    .bar { grid-template-columns: 1fr; justify-items: center; }
    .stage { padding: 4px 8px 8px; }
  }
</style>
