// Central reactive app state, fed by the REST API and the SSE event stream.
import { api, ApiError } from './api';
import { t } from './i18n.svelte';
import { shutter } from './sound';
import type {
  EventMap, ExportJob, Page, Project, ProjectSummary, Status, TriggerSource,
} from './types';

export interface Toast {
  id: number;
  kind: 'info' | 'error' | 'success' | 'warning';
  text: string;
  action?: { label: string; run: () => void };
}

export const app = $state({
  status: null as Status | null,
  online: false, // SSE connection to the daemon
  projects: [] as ProjectSummary[],
  project: null as Project | null, // the active project, with pages
  motion: { level: 0, stable: true },
  lastTrigger: null as { source: TriggerSource; at: number } | null,
  exports: {} as Record<string, ExportJob>,
  toasts: [] as Toast[],
  replaceTarget: null as string | null, // page id armed for re-shoot
  sound: localStorage.getItem('folio.sound') !== 'off',
});

let toastSeq = 0;
export function toast(text: string, kind: Toast['kind'] = 'info', ms = 3500, action?: Toast['action']) {
  const id = ++toastSeq;
  app.toasts.push({ id, kind, text, action });
  setTimeout(() => dismiss(id), ms);
}
export function dismiss(id: number) {
  app.toasts = app.toasts.filter((x) => x.id !== id);
}

export function fail(e: unknown) {
  const msg = e instanceof ApiError ? (e.status === 0 ? t('error.network') : e.message) : String(e);
  toast(t('error.generic', { msg }), 'error', 5000);
}

export function setSound(on: boolean) {
  app.sound = on;
  localStorage.setItem('folio.sound', on ? 'on' : 'off');
}

// ---------- loading ----------

export async function loadProjects() {
  app.projects = await api.projects();
}

export async function loadActiveProject() {
  const id = app.status?.active_project ?? null;
  if (!id) {
    app.project = null;
    return;
  }
  const p = await api.project(id);
  // Ignore a stale response if the active project changed while loading.
  if ((app.status?.active_project ?? null) !== id) return;
  app.project = p;
  if (app.replaceTarget && !p.pages.some((x) => x.id === app.replaceTarget)) app.replaceTarget = null;
}

/** Reload the active project after a failed optimistic update. */
export function rollback(e: unknown) {
  fail(e);
  loadActiveProject().catch(fail);
}

async function refreshAll() {
  try {
    app.status = await api.status();
    await Promise.all([loadProjects(), loadActiveProject()]);
  } catch (e) {
    fail(e);
  }
}

// ---------- actions ----------

export async function selectProject(id: string | null) {
  try {
    app.status = await api.setActive(id);
    app.replaceTarget = null;
    await loadActiveProject();
  } catch (e) {
    fail(e);
  }
}

export async function createProject(name: string) {
  try {
    const p = await api.createProject(name, app.status?.settings.default_profile);
    app.project = p;
    if (app.status) app.status.active_project = p.id;
    await loadProjects();
  } catch (e) {
    fail(e);
  }
}

export async function capture(source: 'ui' | 'key' = 'ui') {
  const p = app.project;
  if (!p) return;
  const replace = app.replaceTarget ?? undefined;
  try {
    await api.capture(p.id, replace ? { replace, source } : { source });
    app.replaceTarget = null;
  } catch (e) {
    fail(e);
  }
}

export async function setAutoCapture(on: boolean) {
  try {
    const s = await api.saveSettings({ auto_capture: on });
    if (app.status) app.status.settings = s;
  } catch (e) {
    fail(e);
  }
}

export function upsertPage(page: Page, index?: number) {
  const p = app.project;
  if (!p) return;
  const i = p.pages.findIndex((x) => x.id === page.id);
  // detected_corners only comes with GET /projects/{id} and the post-processing page_updated; keep it.
  if (i >= 0) p.pages[i] = { ...page, detected_corners: page.detected_corners ?? p.pages[i].detected_corners };
  else if (index !== undefined && index >= 0 && index <= p.pages.length) p.pages.splice(index, 0, page);
  else p.pages.push(page);
}

/** Drop a page from the local state (and disarm re-shoot if it was the target). */
export function removePageLocal(project: string, page: string) {
  if (app.replaceTarget === page) app.replaceTarget = null;
  if (app.project?.id === project) app.project.pages = app.project.pages.filter((x) => x.id !== page);
}

/** Optimistic delete; reloads the project if the daemon refuses. */
export async function deletePage(project: string, page: string, quiet = false) {
  removePageLocal(project, page);
  try {
    await api.deletePage(project, page);
    if (!quiet) toast(t('pages.deleted'), 'info', 1800);
  } catch (e) {
    rollback(e);
  }
}

// ---------- events ----------

let es: EventSource | null = null;
let wasOnline = false;
let retryMs = 1000;
let retryTimer: ReturnType<typeof setTimeout> | undefined;

function on<K extends keyof EventMap>(name: K, fn: (d: EventMap[K]) => void) {
  es!.addEventListener(name, (ev) => {
    // The native EventSource 'error' event (connection trouble) carries no data; it is
    // handled in onerror. Only a named server event has a data payload.
    if (!(ev instanceof MessageEvent) || ev.data == null) return;
    try {
      fn(JSON.parse((ev as MessageEvent).data));
    } catch (err) {
      console.warn('bad event', name, err);
    }
  });
}

// Every (re)connect refetches the full state, so missed events — e.g. when the daemon
// drops a lagging client's stream — are resynced via refreshAll().
export function connect() {
  clearTimeout(retryTimer);
  es?.close();
  es = new EventSource('/api/events');

  es.onopen = () => {
    app.online = true;
    retryMs = 1000;
    if (wasOnline) toast(t('error.reconnected'), 'success', 2000);
    wasOnline = true;
    void refreshAll();
  };
  es.onerror = () => {
    if (app.online) toast(t('error.network'), 'error', 4000);
    app.online = false;
    // The browser retries by itself only while CONNECTING; after an HTTP error response
    // (e.g. a 502 from a proxy) the stream is CLOSED for good, so reconnect manually.
    if (es?.readyState === EventSource.CLOSED) {
      clearTimeout(retryTimer);
      retryTimer = setTimeout(connect, retryMs);
      retryMs = Math.min(retryMs * 2, 30000);
    }
  };

  on('status', (s) => {
    const prevActive = app.status?.active_project;
    app.status = s;
    if (s.active_project !== prevActive) void loadActiveProject();
  });

  on('trigger', (d) => {
    app.lastTrigger = { source: d.source, at: performance.now() };
    if (app.sound) shutter();
  });

  on('page', (d) => {
    if (d.project === app.project?.id) upsertPage(d.page, d.index);
    bumpCount(d.project, 1);
  });

  on('page_updated', (d) => {
    if (d.project === app.project?.id) upsertPage(d.page);
    if (d.page.state === 'error') toast(`${t('pages.error')}: ${d.page.error ?? ''}`, 'error', 5000);
    const s = app.projects.find((x) => x.id === d.project);
    if (s && d.page.thumb && app.project?.pages[0]?.id === d.page.id) s.cover = d.page.thumb;
  });

  on('page_deleted', (d) => {
    removePageLocal(d.project, d.page);
    bumpCount(d.project, -1);
  });

  on('project', (p) => {
    const i = app.projects.findIndex((x) => x.id === p.id);
    if (i >= 0) app.projects[i] = p;
    else app.projects.unshift(p);
    if (app.project?.id === p.id) {
      const profileChanged = JSON.stringify(app.project.profile) !== JSON.stringify(p.profile);
      app.project.name = p.name;
      app.project.profile = p.profile;
      if (profileChanged || p.page_count !== app.project.pages.length) void loadActiveProject();
    }
  });

  on('project_deleted', (d) => {
    app.projects = app.projects.filter((x) => x.id !== d.id);
    if (app.project?.id === d.id) app.project = null;
  });

  on('motion', (m) => {
    app.motion = m;
  });

  on('export', (j) => {
    app.exports[j.job] = j;
  });

  on('warning', (d) => {
    const p = app.project;
    if (!p || p.id !== d.project) return;
    const n = (d.index ?? p.pages.findIndex((x) => x.id === d.page)) + 1;
    if (d.kind === 'blurry') {
      toast(t('warn.blurry', { n }), 'warning', 12000, {
        label: t('pages.reshoot'),
        run: () => (app.replaceTarget = d.page),
      });
    } else if (d.kind === 'layout') {
      const single = d.hint === 'single';
      toast(t(single ? 'warn.layoutToSingle' : 'warn.layoutToSpread', { n }), 'warning', 15000, {
        label: t(single ? 'warn.asSingle' : 'warn.asSpread'),
        run: () => api.setLayout(p.id, d.page, single ? 'single' : 'spread').catch(rollback),
      });
    } else if (d.kind === 'duplicate') {
      const shot = p.pages.find((x) => x.id === d.page)?.shot;
      toast(t('warn.duplicate', { n }), 'warning', 12000, {
        label: t('pages.delete'),
        run: async () => {
          for (const pg of p.pages.filter((x) => x.shot === shot)) await deletePage(p.id, pg.id, true);
        },
      });
    }
  });

  on('error', (d) => {
    if (typeof d?.message === 'string') toast(d.message, 'error', 5000);
  });
}

function bumpCount(project: string, delta: number) {
  const s = app.projects.find((x) => x.id === project);
  if (s) s.page_count = Math.max(0, s.page_count + delta);
}
