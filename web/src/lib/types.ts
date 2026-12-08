// Types mirroring docs/api.md. Keep in sync with the daemon.

export type ColorMode = 'color' | 'gray' | 'bw' | 'original';
export type Layout = 'single' | 'spread';
export type Side = 'left' | 'right' | null;
export type Point = [number, number];
export type Corners = [Point, Point, Point, Point];

export interface Profile {
  color: ColorMode;
  layout: Layout;
  crop: boolean;
  deskew: boolean;
  flatfield: boolean;
}

export interface Page {
  id: string;
  shot: string;
  side: Side;
  created: string;
  state: 'processing' | 'ready' | 'error';
  error: string | null;
  rotation: 0 | 90 | 180 | 270;
  corners: Corners | null;
  /** Corners found by automatic detection, to seed the crop editor. Only in GET /api/projects/{id} and the page_updated event after processing; upsertPage keeps the last known value. */
  detected_corners?: Corners | null;
  profile: Profile | null;
  width: number;
  height: number;
  raw: string;
  image: string | null;
  thumb: string | null;
  rev: number;
  /** variance-of-Laplacian sharpness of the raw shot */
  sharpness?: number | null;
  /** 0..1 blur estimate (1 = very blurry) */
  blur?: number | null;
  /** 'blurry' | 'duplicate' */
  warnings?: string[];
}

export interface Project {
  id: string;
  name: string;
  created: string;
  updated: string;
  profile: Profile;
  pages: Page[];
}

export interface ProjectSummary {
  id: string;
  name: string;
  created: string;
  updated: string;
  profile: Profile;
  page_count: number;
  cover: string | null;
}

export interface DeviceStatus {
  connected: boolean;
  model: string | null;
  model_id: string | null;
  firmware: string | null;
  width: number;
  height: number;
  fps: number;
}

export interface WorkerStatus {
  available: boolean;
  ocr: boolean;
  ocr_languages: string[];
}

export interface Settings {
  auto_capture: boolean;
  auto_sensitivity: number;
  settle_ms: number;
  default_profile: Profile;
}

export interface Status {
  version: string;
  device: DeviceStatus;
  worker: WorkerStatus;
  active_project: string | null;
  calibrated: boolean;
  settings: Settings;
  storage?: { path: string; free_bytes: number | null; volatile: boolean };
}

export type TriggerSource = 'pedal' | 'ui' | 'key' | 'auto' | 'api';

export interface ExportJob {
  job: string;
  project: string;
  state: 'running' | 'done' | 'error';
  progress: number;
  download: string | null;
  error: string | null;
}

export interface ExportRequest {
  format: 'pdf' | 'zip';
  ocr?: boolean;
  languages?: string[];
  raw?: boolean;
}

export interface EventMap {
  status: Status;
  trigger: { source: TriggerSource; project: string; replace?: string | null };
  page: { project: string; page: Page; index: number };
  page_updated: { project: string; page: Page };
  page_deleted: { project: string; page: string };
  project: ProjectSummary;
  project_deleted: { id: string };
  motion: { level: number; stable: boolean };
  export: ExportJob;
  error: { message: string };
  warning: { project: string; page: string; index: number | null; kind: 'blurry' | 'duplicate' | 'layout'; hint?: 'single' | 'spread' | null };
}
