// Typed client for the folio daemon API (docs/api.md).
import type {
  Corners, ExportJob, ExportRequest, Page, Profile, Project, ProjectSummary, Settings, Status,
} from './types';

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

async function req<T>(method: string, path: string, body?: unknown): Promise<T> {
  let res: Response;
  try {
    res = await fetch(path, {
      method,
      headers: body !== undefined ? { 'Content-Type': 'application/json' } : undefined,
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
  } catch {
    throw new ApiError(0, 'network');
  }
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    try {
      const j = await res.json();
      if (j?.error) msg = j.error;
    } catch { /* not json */ }
    throw new ApiError(res.status, msg);
  }
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

export const api = {
  status: () => req<Status>('GET', '/api/status'),

  projects: () => req<ProjectSummary[]>('GET', '/api/projects'),
  project: (id: string) => req<Project>('GET', `/api/projects/${id}`),
  createProject: (name: string, profile?: Profile) =>
    req<Project>('POST', '/api/projects', profile ? { name, profile } : { name }),
  updateProject: (id: string, patch: { name?: string; profile?: Profile; order?: string[] }) =>
    req<Project>('PATCH', `/api/projects/${id}`, patch),
  deleteProject: (id: string) => req<void>('DELETE', `/api/projects/${id}`),
  setActive: (project: string | null) => req<Status>('PUT', '/api/active', { project }),

  capture: (id: string, opts: { replace?: string; after?: string; source?: 'ui' | 'key' } = {}) =>
    req<{ shot: string }>('POST', `/api/projects/${id}/capture`, opts),

  updatePage: (
    id: string,
    page: string,
    patch: { rotation?: number; corners?: Corners | null; profile?: Profile | null },
  ) => req<Page>('PATCH', `/api/projects/${id}/pages/${page}`, patch),
  deletePage: (id: string, page: string) => req<void>('DELETE', `/api/projects/${id}/pages/${page}`),
  reprocess: (id: string, page: string) =>
    req<Page>('POST', `/api/projects/${id}/pages/${page}/reprocess`),
  /** process the page's shot again as one page or as a spread */
  setLayout: (id: string, page: string, layout: 'single' | 'spread') =>
    req<{ pages: Page[] }>('POST', `/api/projects/${id}/pages/${page}/layout`, { layout }),

  exportProject: (id: string, body: ExportRequest) =>
    req<{ job: string }>('POST', `/api/projects/${id}/export`, body),
  exportJob: (job: string) => req<ExportJob>('GET', `/api/exports/${job}`),

  focus: () => req<{ position: number }>('POST', '/api/device/focus'),
  calibrate: () => req<Status>('POST', '/api/device/calibrate'),
  uncalibrate: () => req<Status>('DELETE', '/api/device/calibrate'),

  settings: () => req<Settings>('GET', '/api/settings'),
  saveSettings: (s: Partial<Settings>) => req<Settings>('PUT', '/api/settings', s),
};

/** Append a cache-busting revision to a file URL. */
export function withRev(url: string | null, rev: number): string | null {
  if (!url) return null;
  return `${url}${url.includes('?') ? '&' : '?'}v=${rev}`;
}
