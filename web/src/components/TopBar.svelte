<script lang="ts">
  import Icon from './Icon.svelte';
  import { app } from '../lib/store.svelte';
  import { t } from '../lib/i18n.svelte';

  let { onSettings, onMenu, onHelp }: { onSettings: () => void; onMenu: () => void; onHelp: () => void } =
    $props();

  const dev = $derived(app.status?.device);
  const connected = $derived(app.online && !!dev?.connected);
</script>

<header class="top">
  <button class="btn ghost icon menu" onclick={onMenu} aria-label={t('projects.title')}>
    <Icon name="menu" />
  </button>
  <div class="brand">
    <svg class="logo" viewBox="0 0 64 64" aria-hidden="true">
      <path d="M18 14h20l10 10v26a2 2 0 0 1-2 2H18a2 2 0 0 1-2-2V16a2 2 0 0 1 2-2z" fill="var(--accent)" />
      <path d="M38 14v10h10" fill="var(--accent-strong)" opacity="0.6" />
      <path d="M23 33h18M23 39h18M23 45h11" stroke="var(--bg)" stroke-width="3.2" stroke-linecap="round" />
    </svg>
    <span class="name">folio</span>
    <span class="tag">{t('app.tagline')}</span>
  </div>

  <div class="spacer"></div>

  <div class="pill" class:ok={connected} class:bad={!connected} title={dev?.firmware ?? ''}>
    <span class="dot"></span>
    {#if !app.online}
      {t('live.connecting')}
    {:else if connected && dev}
      <span class="model">{dev.model ?? t('device.connected')}</span>
      <span class="fps mono">{t('device.fps', { fps: dev.fps.toFixed(1) })}</span>
    {:else}
      {t('device.disconnected')}
    {/if}
  </div>

  <button class="btn ghost icon" onclick={onHelp} aria-label={t('shortcuts.title')} title="?">
    <Icon name="help" />
  </button>
  <button class="btn ghost icon" onclick={onSettings} aria-label={t('settings.title')}>
    <Icon name="settings" />
  </button>
</header>

<style>
  .top {
    height: 56px;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 0 12px 0 16px;
    border-bottom: 1px solid var(--line);
    background: color-mix(in srgb, var(--bg-elev) 85%, transparent);
    backdrop-filter: blur(12px);
    position: relative;
    z-index: 5;
  }
  .brand { display: flex; align-items: center; gap: 10px; }
  .logo { width: 28px; height: 28px; }
  .name { font-weight: 700; font-size: 18px; letter-spacing: -0.02em; }
  .tag { color: var(--text-faint); font-size: 13px; padding-left: 10px; border-left: 1px solid var(--line); }
  .spacer { flex: 1; }
  .menu { display: none; }

  .pill {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    height: 30px;
    padding: 0 12px;
    border-radius: 15px;
    font-size: 13px;
    font-weight: 500;
    border: 1px solid var(--line);
    background: var(--bg-elev-2);
    margin-right: 4px;
    white-space: nowrap;
  }
  .pill .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--text-faint); }
  .pill.ok .dot { background: var(--ok); box-shadow: 0 0 0 3px var(--ok-soft); }
  .pill.bad { color: var(--danger); border-color: color-mix(in srgb, var(--danger) 35%, transparent); background: var(--danger-soft); }
  .pill.bad .dot { background: var(--danger); animation: blink 1.6s infinite; }
  .fps { color: var(--text-faint); }
  @keyframes blink { 50% { opacity: 0.3; } }

  @media (max-width: 760px) {
    .menu { display: inline-flex; }
    .tag, .fps { display: none; }
    .model { max-width: 120px; overflow: hidden; text-overflow: ellipsis; }
  }
</style>
