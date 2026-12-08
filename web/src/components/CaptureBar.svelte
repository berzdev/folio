<script lang="ts">
  import Icon from './Icon.svelte';
  import { app, capture, setAutoCapture, rollback } from '../lib/store.svelte';
  import { t, pages } from '../lib/i18n.svelte';
  import { api } from '../lib/api';
  import type { ColorMode, Layout } from '../lib/types';

  let { onExport }: { onExport: () => void } = $props();

  const p = $derived(app.project);
  const connected = $derived(app.online && !!app.status?.device.connected);
  const auto = $derived(!!app.status?.settings.auto_capture);
  const colors: ColorMode[] = ['color', 'gray', 'bw', 'original'];

  let pressed = $state(false);
  // Brief "pressed" animation on any trigger (pedal included) so the button echoes the pedal.
  $effect(() => {
    if (!app.lastTrigger) return;
    pressed = true;
    const tm = setTimeout(() => (pressed = false), 180);
    return () => clearTimeout(tm);
  });

  async function setProfile(patch: Partial<{ color: ColorMode; layout: Layout }>) {
    if (!p) return;
    const profile = { ...p.profile, ...patch };
    p.profile = profile;
    try {
      await api.updateProject(p.id, { profile });
    } catch (e) {
      rollback(e);
    }
  }
</script>

<div class="bar">
  <div class="group left">
    <div class="seg" role="group" aria-label={t('profile.colorGroup')}>
      {#each colors as c}
        <button class:on={p?.profile.color === c} disabled={!p} onclick={() => setProfile({ color: c })}>
          {t(`profile.${c}`)}
        </button>
      {/each}
    </div>
    <div class="seg" role="group" aria-label={t('profile.layoutGroup')}>
      <button
        class:on={p?.profile.layout === 'single'}
        disabled={!p}
        title={t('profile.singleHint')}
        onclick={() => setProfile({ layout: 'single' })}
      ><Icon name="page" size={15} />{t('profile.single')}</button>
      <button
        class:on={p?.profile.layout === 'spread'}
        disabled={!p}
        title={t('profile.spreadHint')}
        onclick={() => setProfile({ layout: 'spread' })}
      ><Icon name="book" size={15} />{t('profile.spread')}</button>
    </div>
  </div>

  <div class="shutter-wrap">
    <button
      class="shutter"
      class:pressed
      disabled={!p || !connected}
      onclick={() => capture('ui')}
      aria-label={t('capture.button')}
    >
      <span class="ring"><span class="core"><Icon name="camera" size={26} stroke={2} /></span></span>
    </button>
    <span class="hint">{t('capture.hint')}</span>
  </div>

  <div class="group right">
    <button
      class="auto"
      class:on={auto}
      disabled={!connected}
      title={t('capture.autoHint')}
      onclick={() => setAutoCapture(!auto)}
    >
      <span class="switch" class:on={auto}></span>
      <span>{t('capture.auto')}</span>
    </button>
    <div class="count">
      <strong>{p?.pages.length ?? 0}</strong>
      <span class="muted">{p ? pages(p.pages.length).replace(/^\d+\s*/, '') : ''}</span>
    </div>
    <button class="btn" disabled={!p || !p.pages.length} onclick={onExport}>
      <Icon name="download" size={16} />
      {t('export.button')}
    </button>
  </div>
</div>

<style>
  .bar {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 16px;
    padding: 14px 4px 4px;
  }
  .group { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .group.right { justify-content: flex-end; }
  .shutter-wrap { display: grid; justify-items: center; gap: 6px; }
  .shutter {
    width: 84px;
    height: 84px;
    border-radius: 50%;
    padding: 5px;
    background: conic-gradient(from 200deg, var(--accent-strong), var(--accent), #e8873a, var(--accent-strong));
    box-shadow: 0 8px 30px color-mix(in srgb, var(--accent) 35%, transparent);
    transition: transform 0.12s var(--ease), box-shadow 0.2s;
  }
  .shutter:hover:not(:disabled) { transform: scale(1.04); box-shadow: 0 10px 40px color-mix(in srgb, var(--accent) 50%, transparent); }
  .shutter:active:not(:disabled), .shutter.pressed { transform: scale(0.92); }
  .shutter:disabled { filter: grayscale(1); opacity: 0.4; box-shadow: none; }
  .ring {
    display: grid;
    place-items: center;
    width: 100%;
    height: 100%;
    border-radius: 50%;
    background: var(--bg);
    padding: 4px;
  }
  .core {
    width: 100%;
    height: 100%;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--accent);
    color: var(--accent-ink);
  }
  .hint { font-size: 11px; color: var(--text-faint); letter-spacing: 0.02em; }
  .auto {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    height: 36px;
    padding: 0 12px 0 8px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--line);
    background: var(--bg-elev-2);
    font-weight: 500;
  }
  .auto.on { border-color: color-mix(in srgb, var(--accent) 45%, transparent); background: var(--accent-soft); }
  .count { display: flex; align-items: baseline; gap: 5px; padding: 0 4px; }
  .count strong { font-size: 20px; font-variant-numeric: tabular-nums; }

  @media (max-width: 1280px) {
    .bar { grid-template-columns: 1fr auto; }
    .group.left { grid-column: 1 / -1; order: 3; justify-content: center; }
    .shutter-wrap { order: 1; justify-self: start; }
    .group.right { order: 2; }
  }
  @media (max-width: 760px) {
    .bar { display: flex; flex-wrap: wrap; justify-content: center; gap: 10px; padding-top: 10px; }
    .shutter-wrap { order: 2; }
    .group.right { order: 1; width: 100%; justify-content: space-between; flex-wrap: nowrap; }
    .group.left { order: 3; width: 100%; flex-wrap: wrap; justify-content: center; }
    .shutter { width: 72px; height: 72px; }
    .hint { display: none; }
    .seg { flex: none; }
    .seg button { padding: 0 9px; }
  }
</style>
