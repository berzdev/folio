<script lang="ts">
  import TopBar from './components/TopBar.svelte';
  import ProjectList from './components/ProjectList.svelte';
  import LiveView from './components/LiveView.svelte';
  import CaptureBar from './components/CaptureBar.svelte';
  import PageStrip from './components/PageStrip.svelte';
  import PageViewer from './components/PageViewer.svelte';
  import ExportDialog from './components/ExportDialog.svelte';
  import SettingsDrawer from './components/SettingsDrawer.svelte';
  import Shortcuts from './components/Shortcuts.svelte';
  import Toasts from './components/Toasts.svelte';
  import { app, connect, capture, setAutoCapture, toast, deletePage } from './lib/store.svelte';
  import { t } from './lib/i18n.svelte';

  let viewer = $state<number | null>(null);
  let showExport = $state(false);
  let showSettings = $state(false);
  let showHelp = $state(false);
  let showProjects = $state(false); // mobile drawer

  $effect(() => {
    connect();
  });

  const modalOpen = $derived(viewer !== null || showExport || showSettings || showHelp);

  // Delete-last needs a second press within 3 s (confirm toast).
  let armedDelete = 0;

  async function deleteLast() {
    const p = app.project;
    const last = p?.pages.at(-1);
    if (!p || !last) return;
    if (performance.now() - armedDelete > 3000) {
      armedDelete = performance.now();
      toast(t('pages.deleteLastConfirm'), 'info', 3000);
      return;
    }
    armedDelete = 0;
    await deletePage(p.id, last.id);
  }

  // Focus left on a button by a mouse click must not steal Space from capturing; focus moved
  // there with Tab (keyboard users) keeps the normal button behaviour.
  let focusByPointer = false;
  function onPointerDown() {
    focusByPointer = true;
  }

  function onKey(e: KeyboardEvent) {
    if (e.key === 'Tab') focusByPointer = false;
    if (e.defaultPrevented) return;
    const el = e.target instanceof Element ? e.target : null;
    if (el?.closest('input, textarea, select, [contenteditable]')) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;

    if (e.key === 'Escape') {
      // One layer per press: dialogs first (the viewer handles its own Esc), then the drawer, then re-shoot.
      if (showHelp) showHelp = false;
      else if (showExport) showExport = false;
      else if (showSettings) showSettings = false;
      else if (viewer !== null) return;
      else if (showProjects) showProjects = false;
      else if (app.replaceTarget) app.replaceTarget = null;
      else return;
      e.preventDefault(); // tells the viewer's handler this press is used up
      return;
    }
    if (e.key === '?') {
      showHelp = !showHelp;
      e.preventDefault();
      return;
    }
    if (modalOpen) return; // viewer handles its own keys

    const space = e.key === ' ' || e.code === 'Space';
    const del = e.key === 'Backspace' || e.key === 'Delete';
    // Space/Delete on a focused control belongs to that control.
    if ((space || del) && !focusByPointer && el?.closest('button, [role=button], a')) return;

    if (space) {
      e.preventDefault();
      if (!e.repeat && !showProjects) capture('key');
    } else if (e.key === 'a' || e.key === 'A') {
      setAutoCapture(!app.status?.settings.auto_capture);
    } else if (del) {
      e.preventDefault();
      deleteLast();
    }
  }
</script>

<svelte:window onkeydown={onKey} onpointerdown={onPointerDown} />

<div class="app">
  <TopBar
    onSettings={() => (showSettings = true)}
    onMenu={() => (showProjects = !showProjects)}
    onHelp={() => (showHelp = true)}
  />
  {#if app.status?.storage?.volatile}
    <div class="banner">{t('warn.volatile', { path: app.status.storage.path })}</div>
  {:else if app.status?.storage?.free_bytes != null && app.status.storage.free_bytes < 2e9}
    <div class="banner">{t('warn.lowSpace', { gb: (app.status.storage.free_bytes / 1e9).toFixed(1) })}</div>
  {/if}
  <div class="main">
    <div class="projects" class:open={showProjects}>
      <ProjectList onPicked={() => (showProjects = false)} />
    </div>
    {#if showProjects}
      <div class="scrim" role="presentation" onclick={() => (showProjects = false)}></div>
    {/if}
    <main class="center">
      <LiveView paused={viewer !== null} />
      <CaptureBar onExport={() => (showExport = true)} />
    </main>
    <div class="pages">
      <PageStrip onOpen={(i) => (viewer = i)} />
    </div>
  </div>
</div>

{#if viewer !== null}
  <PageViewer bind:index={viewer} onClose={() => (viewer = null)} />
{/if}
{#if showExport}
  <ExportDialog onClose={() => (showExport = false)} />
{/if}
{#if showSettings}
  <SettingsDrawer
    onClose={() => (showSettings = false)}
    onShortcuts={() => { showSettings = false; showHelp = true; }}
  />
{/if}
{#if showHelp}
  <Shortcuts onClose={() => (showHelp = false)} />
{/if}
<Toasts />

<style>
  .app { height: 100%; display: flex; flex-direction: column; }
  .banner {
    padding: 8px 16px; text-align: center; font-weight: 600; font-size: 13px;
    background: color-mix(in srgb, var(--accent) 22%, var(--bg-elev-1, var(--bg)));
    border-bottom: 1px solid color-mix(in srgb, var(--accent) 50%, transparent);
  }
  .main {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: 272px minmax(0, 1fr) 300px;
    position: relative;
  }
  .projects, .pages { min-height: 0; }
  .center { min-width: 0; min-height: 0; display: flex; flex-direction: column; padding: 16px 18px 14px; }
  .scrim { display: none; }

  @media (min-width: 1600px) {
    .main { grid-template-columns: 300px minmax(0, 1fr) 380px; }
  }
  @media (max-width: 1100px) {
    .main { grid-template-columns: 240px minmax(0, 1fr) 240px; }
  }
  @media (max-width: 760px) {
    .main { grid-template-columns: minmax(0, 1fr); grid-template-rows: minmax(0, 1fr) 200px; }
    .center { padding: 10px 10px 8px; }
    .projects {
      position: absolute;
      inset: 0 auto 0 0;
      width: min(300px, 85vw);
      z-index: 20;
      transform: translateX(-100%);
      transition: transform 0.25s var(--ease);
      box-shadow: var(--shadow);
    }
    .projects.open { transform: none; }
    .scrim { display: block; position: absolute; inset: 0; z-index: 15; background: rgba(0, 0, 0, 0.45); }
    .pages :global(.strip) { border-left: none; border-top: 1px solid var(--line); }
    .pages :global(.grid) {
      grid-auto-flow: column;
      grid-template-columns: none;
      grid-auto-columns: 84px;
      overflow-x: auto;
      overflow-y: hidden;
    }
  }
</style>
