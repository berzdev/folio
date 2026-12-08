<script lang="ts">
  import Icon from './Icon.svelte';
  import { app } from '../lib/store.svelte';
  import { t } from '../lib/i18n.svelte';
  import type { TriggerSource } from '../lib/types';

  // paused: the full-screen viewer covers us — drop the stream so the daemon stops encoding.
  let { paused = false }: { paused?: boolean } = $props();

  const connected = $derived(app.online && !!app.status?.device.connected);
  const auto = $derived(!!app.status?.settings.auto_capture);
  let hidden = $state(document.hidden);
  const live = $derived(connected && !paused && !hidden);

  // Re-open the MJPEG stream whenever the device (re)connects or the view becomes visible again.
  let streamKey = $state(0);
  let wasLive = false;
  $effect(() => {
    if (live && !wasLive) streamKey++;
    wasLive = live;
  });
  let loaded = $state(false);
  $effect(() => {
    void streamKey;
    loaded = false;
  });

  // Flash + source badge on every trigger.
  let flash = $state(0);
  let badge = $state<{ source: TriggerSource; n: number } | null>(null);
  let badgeTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const tr = app.lastTrigger;
    if (!tr) return;
    flash = tr.at;
    badge = { source: tr.source, n: tr.at };
    clearTimeout(badgeTimer);
    badgeTimer = setTimeout(() => (badge = null), 1400);
  });

  // Auto-capture ring: `level` is the amount of motion; the ring fills as the page settles.
  const ring = $derived(1 - Math.max(0, Math.min(1, app.motion.level)));
  const R = 22;
  const C = 2 * Math.PI * R;

  const replaceIndex = $derived(
    app.replaceTarget && app.project ? app.project.pages.findIndex((p) => p.id === app.replaceTarget) + 1 : 0,
  );
</script>

<svelte:document onvisibilitychange={() => (hidden = document.hidden)} />

<div class="live" class:dim={!app.project}>
  {#if connected}
    {#if live}
      {#key streamKey}
        <img
          class="stream"
          class:ready={loaded}
          src={`/api/stream.mjpg?k=${streamKey}`}
          alt={t('live.alt')}
          onload={() => (loaded = true)}
          onerror={() => setTimeout(() => streamKey++, 1500)}
        />
      {/key}
    {/if}
    {#if !loaded}
      <div class="center"><span class="spinner"></span></div>
    {/if}
  {:else}
    <div class="center placeholder">
      <div class="glyph"><Icon name="usb" size={34} stroke={1.4} /></div>
      <h3>{app.online ? t('live.noDevice.title') : t('live.connecting')}</h3>
      {#if app.online}<p>{t('live.noDevice.body')}</p>{/if}
    </div>
  {/if}

  {#if connected && !app.project}
    <div class="center overlay">
      <div class="card">
        <Icon name="folder" size={28} stroke={1.4} />
        <h3>{t('live.noProject.title')}</h3>
        <p>{t('live.noProject.body')}</p>
      </div>
    </div>
  {/if}

  {#key flash}
    {#if flash}<div class="flash"></div>{/if}
  {/key}

  {#if badge}
    {#key badge.n}
      <div class="badge">
        <Icon name={badge.source === 'pedal' ? 'pedal' : badge.source === 'auto' ? 'sparkle' : 'camera'} size={15} />
        {t(`source.${badge.source}`)}
      </div>
    {/key}
  {/if}

  {#if auto && connected}
    <div class="auto" class:stable={app.motion.stable} title={t('capture.autoHint')}>
      <svg viewBox="0 0 52 52">
        <circle cx="26" cy="26" r={R} class="track" />
        <circle
          cx="26"
          cy="26"
          r={R}
          class="fill"
          stroke-dasharray={C}
          stroke-dashoffset={C * (1 - (app.motion.stable ? 1 : ring))}
        />
      </svg>
      <span>{t('capture.auto')}</span>
    </div>
  {/if}

  {#if replaceIndex > 0}
    <div class="armed">
      <Icon name="reshoot" size={15} />
      {t('pages.reshootArmed', { n: replaceIndex })}
      <button class="btn ghost sm icon" onclick={() => (app.replaceTarget = null)} aria-label={t('common.cancel')}>
        <Icon name="x" size={14} />
      </button>
    </div>
  {/if}
</div>

<style>
  .live {
    position: relative;
    flex: 1;
    min-height: 0;
    border-radius: var(--radius-lg);
    background:
      radial-gradient(ellipse at center, color-mix(in srgb, var(--bg-elev-2) 70%, transparent), transparent 70%),
      repeating-conic-gradient(var(--bg-elev) 0 25%, var(--bg) 0 50%) 0 0 / 24px 24px;
    border: 1px solid var(--line);
    overflow: hidden;
    display: grid;
  }
  .stream {
    width: 100%;
    height: 100%;
    object-fit: contain;
    opacity: 0;
    transition: opacity 0.4s;
    grid-area: 1 / 1;
  }
  .stream.ready { opacity: 1; }
  .center {
    grid-area: 1 / 1;
    display: grid;
    place-items: center;
    align-content: center;
    text-align: center;
    padding: 24px;
  }
  .placeholder h3, .card h3 { margin: 12px 0 6px; font-size: 17px; }
  .placeholder p, .card p { margin: 0; color: var(--text-dim); max-width: 360px; }
  .glyph {
    width: 72px;
    height: 72px;
    border-radius: 22px;
    display: grid;
    place-items: center;
    background: var(--bg-elev-2);
    border: 1px solid var(--line);
    color: var(--text-dim);
  }
  .overlay { background: color-mix(in srgb, var(--bg) 55%, transparent); backdrop-filter: blur(3px); }
  .card {
    background: var(--bg-elev);
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    padding: 24px 28px;
    box-shadow: var(--shadow);
    display: grid;
    justify-items: center;
    color: var(--text-dim);
    animation: pop 0.25s var(--ease);
  }
  .card h3 { color: var(--text); }
  .spinner {
    width: 28px;
    height: 28px;
    border-radius: 50%;
    border: 3px solid var(--line-strong);
    border-top-color: var(--accent);
    animation: spin 0.8s linear infinite;
  }
  .flash {
    position: absolute;
    inset: 0;
    background: #fff;
    pointer-events: none;
    animation: flash 0.45s ease-out forwards;
  }
  @keyframes flash {
    0% { opacity: 0.75; }
    100% { opacity: 0; }
  }
  .badge {
    position: absolute;
    top: 14px;
    left: 50%;
    transform: translateX(-50%);
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 6px 12px;
    border-radius: 999px;
    background: rgba(10, 12, 16, 0.75);
    color: #fff;
    font-weight: 600;
    font-size: 13px;
    backdrop-filter: blur(8px);
    animation: badge 1.4s var(--ease) forwards;
  }
  @keyframes badge {
    0% { opacity: 0; transform: translate(-50%, -8px); }
    12% { opacity: 1; transform: translate(-50%, 0); }
    80% { opacity: 1; }
    100% { opacity: 0; }
  }
  .auto {
    position: absolute;
    right: 14px;
    top: 14px;
    width: 52px;
    height: 52px;
    display: grid;
    place-items: center;
    color: #fff;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    background: rgba(10, 12, 16, 0.6);
    border-radius: 50%;
    backdrop-filter: blur(8px);
  }
  .auto svg { position: absolute; inset: 0; transform: rotate(-90deg); }
  .auto .track { fill: none; stroke: rgba(255, 255, 255, 0.15); stroke-width: 3; }
  .auto .fill { fill: none; stroke: var(--accent); stroke-width: 3; stroke-linecap: round; transition: stroke-dashoffset 0.25s linear; }
  .auto.stable .fill { stroke: var(--ok); }
  .armed {
    position: absolute;
    left: 14px;
    bottom: 14px;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 4px 4px 4px 12px;
    border-radius: 999px;
    background: var(--accent);
    color: var(--accent-ink);
    font-weight: 600;
    font-size: 13px;
    box-shadow: var(--shadow);
    animation: pop 0.2s var(--ease);
  }
  .armed :global(.btn) { color: var(--accent-ink); }
</style>
