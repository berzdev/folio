<script lang="ts">
  import Icon from './Icon.svelte';
  import Modal from './Modal.svelte';
  import { app, fail, toast, setSound } from '../lib/store.svelte';
  import { t, i18n, setLang } from '../lib/i18n.svelte';
  import { api } from '../lib/api';
  import type { ColorMode, Layout, Profile, Settings } from '../lib/types';

  let { onClose, onShortcuts }: { onClose: () => void; onShortcuts: () => void } = $props();

  const st = $derived(app.status);
  const dev = $derived(st?.device);
  const settings = $derived(st?.settings);

  let focusing = $state(false);
  let calibrating = $state(false);
  let calStep = $state(false); // showing the "clear the mat" confirmation

  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let pending: Partial<Settings> = {}; // merged patches waiting for the debounce
  function save(patch: Partial<Settings>) {
    if (!app.status) return;
    app.status.settings = { ...app.status.settings, ...patch };
    pending = { ...pending, ...patch };
    clearTimeout(saveTimer);
    saveTimer = setTimeout(async () => {
      const body = pending;
      pending = {};
      try {
        const s = await api.saveSettings(body);
        if (app.status) app.status.settings = s;
      } catch (e) {
        fail(e);
      }
    }, 250);
  }

  function setDefault(patch: Partial<Profile>) {
    if (!settings) return;
    save({ default_profile: { ...settings.default_profile, ...patch } });
  }

  async function focus() {
    focusing = true;
    try {
      const r = await api.focus();
      toast(t('settings.focusDone', { p: r.position }), 'success');
    } catch (e) {
      fail(e);
    } finally {
      focusing = false;
    }
  }

  async function calibrate() {
    calibrating = true;
    try {
      app.status = await api.calibrate();
      calStep = false;
      toast(t('settings.calibrated'), 'success');
    } catch (e) {
      fail(e);
    } finally {
      calibrating = false;
    }
  }

  async function uncalibrate() {
    try {
      app.status = await api.uncalibrate();
    } catch (e) {
      fail(e);
    }
  }

  const colors: ColorMode[] = ['color', 'gray', 'bw', 'original'];
  const layouts: Layout[] = ['single', 'spread'];
</script>

<Modal title={t('settings.title')} variant="drawer" width="420px" {onClose}>
  <div class="content">
    <section>
      <h3>{t('settings.device')}</h3>
      {#if dev?.connected}
        <dl>
          <dt>{t('settings.model')}</dt><dd>{dev.model ?? '—'}</dd>
          <dt>{t('settings.firmware')}</dt><dd class="mono">{dev.firmware ?? '—'}</dd>
          <dt>{t('settings.resolution')}</dt><dd class="mono">{dev.width} × {dev.height} ({((dev.width * dev.height) / 1e6).toFixed(0)} MP)</dd>
          <dt>{t('settings.rate')}</dt><dd class="mono">{dev.fps.toFixed(1)} fps</dd>
        </dl>
        <button class="btn" onclick={focus} disabled={focusing}>
          {#if focusing}<span class="spin"></span>{:else}<Icon name="focus" size={16} />{/if}
          {t('settings.focus')}
        </button>
      {:else}
        <p class="muted">{t('live.noDevice.body')}</p>
      {/if}
    </section>

    <section>
      <h3>{t('settings.calibration')}</h3>
      <div class="cal">
        <span class="state" class:ok={st?.calibrated}>
          <Icon name={st?.calibrated ? 'check' : 'sun'} size={15} />
          {st?.calibrated ? t('settings.calibrated') : t('settings.notCalibrated')}
        </span>
        {#if st?.calibrated}
          <button class="btn sm ghost danger" onclick={uncalibrate}>{t('settings.removeCalibration')}</button>
        {/if}
      </div>
      {#if calStep}
        <div class="callout">
          <Icon name="sun" size={18} />
          <p>{t('settings.calibrationBody')}</p>
        </div>
        <div class="row-actions">
          <button class="btn ghost" onclick={() => (calStep = false)}>{t('common.cancel')}</button>
          <button class="btn primary" onclick={calibrate} disabled={calibrating || !dev?.connected}>
            {#if calibrating}<span class="spin"></span>{/if}
            {t('settings.calibrate')}
          </button>
        </div>
      {:else}
        <p class="muted small">{t('settings.calibrationBody')}</p>
        <button class="btn" onclick={() => (calStep = true)} disabled={!dev?.connected}>
          <Icon name="sun" size={16} />{t('settings.calibrate')}
        </button>
      {/if}
    </section>

    {#if settings}
      <section>
        <h3>{t('settings.capture')}</h3>
        <div class="line">
          <span>{t('settings.autoCapture')}<small>{t('capture.autoHint')}</small></span>
          <button class="switch" class:on={settings.auto_capture} onclick={() => save({ auto_capture: !settings.auto_capture })} aria-label={t('settings.autoCapture')}></button>
        </div>
        <label class="slider">
          <span>{t('settings.sensitivity')} <span class="mono faint">{Math.round(settings.auto_sensitivity * 100)}%</span></span>
          <input type="range" min="0" max="1" step="0.05" value={settings.auto_sensitivity}
            oninput={(e) => save({ auto_sensitivity: +(e.currentTarget as HTMLInputElement).value })} />
        </label>
        <label class="slider">
          <span>{t('settings.settle')} <span class="mono faint">{settings.settle_ms} ms</span></span>
          <input type="range" min="0" max="1500" step="50" value={settings.settle_ms}
            oninput={(e) => save({ settle_ms: +(e.currentTarget as HTMLInputElement).value })} />
        </label>
      </section>

      <section>
        <h3>{t('settings.defaultProfile')}</h3>
        <div class="seg wide">
          {#each colors as c}
            <button class:on={settings.default_profile.color === c} onclick={() => setDefault({ color: c })}>{t(`profile.${c}`)}</button>
          {/each}
        </div>
        <div class="seg wide">
          {#each layouts as l}
            <button class:on={settings.default_profile.layout === l} onclick={() => setDefault({ layout: l })}>
              <Icon name={l === 'single' ? 'page' : 'book'} size={15} />{t(`profile.${l}`)}
            </button>
          {/each}
        </div>
        {#each [['crop', 'settings.crop'], ['deskew', 'settings.deskew'], ['flatfield', 'settings.flatfield']] as const as [k, label]}
          <div class="line">
            <span>{t(label)}</span>
            <button class="switch" class:on={settings.default_profile[k]} onclick={() => setDefault({ [k]: !settings.default_profile[k] })} aria-label={t(label)}></button>
          </div>
        {/each}
      </section>
    {/if}

    <section>
      <h3>{t('settings.app')}</h3>
      <div class="line">
        <span>{t('settings.language')}</span>
        <div class="seg">
          <button class:on={i18n.lang === 'de'} onclick={() => setLang('de')}>Deutsch</button>
          <button class:on={i18n.lang === 'en'} onclick={() => setLang('en')}>English</button>
        </div>
      </div>
      <div class="line">
        <span>{t('settings.sound')}</span>
        <button class="switch" class:on={app.sound} onclick={() => setSound(!app.sound)} aria-label={t('settings.sound')}></button>
      </div>
      <button class="btn ghost" onclick={onShortcuts}><Icon name="keyboard" size={16} />{t('settings.shortcuts')}</button>
      <p class="faint small mono">{t('settings.version', { v: st?.version ?? '?' })}</p>
    </section>
  </div>
</Modal>

<style>
  .content { padding: 4px 20px 24px; }
  section { padding: 18px 0; border-bottom: 1px solid var(--line); display: grid; gap: 12px; justify-items: start; }
  section:last-child { border-bottom: none; }
  h3 { margin: 0; font-size: 12px; text-transform: uppercase; letter-spacing: 0.08em; color: var(--text-faint); font-weight: 600; }
  dl { margin: 0; display: grid; grid-template-columns: auto 1fr; gap: 6px 16px; width: 100%; }
  dt { color: var(--text-dim); }
  dd { margin: 0; text-align: right; overflow: hidden; text-overflow: ellipsis; }
  .line { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; }
  .line small { display: block; color: var(--text-faint); font-size: 12px; }
  .slider { display: grid; gap: 6px; width: 100%; }
  .slider input { padding: 0; accent-color: var(--accent); border: none; background: none; }
  .seg.wide { width: 100%; }
  .seg.wide button { flex: 1; justify-content: center; }
  .small { font-size: 12px; margin: 0; }
  .cal { display: flex; align-items: center; justify-content: space-between; width: 100%; }
  .state { display: inline-flex; align-items: center; gap: 6px; color: var(--text-dim); font-weight: 500; }
  .state.ok { color: var(--ok); }
  .callout {
    display: flex;
    gap: 10px;
    padding: 12px;
    border-radius: var(--radius);
    background: var(--accent-soft);
    border: 1px solid color-mix(in srgb, var(--accent) 35%, transparent);
    color: var(--text);
  }
  .callout p { margin: 0; }
  .row-actions { display: flex; gap: 8px; justify-self: end; }
  .spin {
    width: 14px; height: 14px; border-radius: 50%;
    border: 2px solid var(--line-strong); border-top-color: var(--accent);
    animation: spin 0.8s linear infinite;
  }
</style>
