# folio web UI

The web UI is a single-page app in `web/`. You use it in any browser at `http://<host>:8470`.
`foliod` embeds the built files from `web/dist/`, so the app needs no separate server.

**Stack:** Svelte 5 (runes), TypeScript and Vite. The CSS is hand-written with custom properties and there is no UI library.
The only runtime dependency is Svelte, which compiles away. The production bundle is about 40 kB gzipped.
The UI is dark by default and follows `prefers-color-scheme` to switch to light.
The layout works on desktop, tablet and phone. On a phone the project list moves into a drawer and the pages become a horizontal strip.

## Develop

```bash
cd web
npm install
npm run mock     # fake daemon on :8470 (no scanner needed)
npm run dev      # UI with hot reload on http://localhost:5173
```

The Vite dev and preview servers proxy `/api` and `/files` to `http://localhost:8470`.
Set `FOLIO_API=http://host:port` to proxy to another address, such as a real `foliod` on the scanner machine.

| script | what it does |
|---|---|
| `npm run dev` | dev server with HMR |
| `npm run build` | production build to `web/dist/` (works offline once installed) |
| `npm run check` | `svelte-check` type check (must report 0 errors) |
| `npm run mock` | mock daemon (`web/mock/server.mjs`, plain Node, no deps) |

TypeScript is pinned to 5.x, because `svelte-check` does not work with TypeScript 7 yet.

### Mock daemon

`web/mock/server.mjs` keeps all the endpoints of [api.md](api.md) in memory. If `web/dist/` exists, it also serves it, so
`npm run build && npm run mock` gives you the whole app at `http://localhost:8470`.

- **Live view:** a generated "open book" at about 7 fps with a moving scan line. The mock sends PNG frames in
  `multipart/x-mixed-replace`; the real daemon sends JPEG. Both work in an `<img>`.
- **Capture:** sends `trigger`, waits `settle_ms`, then adds 1 page (2 with the `spread` layout) in state `processing`. Each page becomes `ready` after about 1 s.
  Every 7th page fails on its first run, so you can see the error state.
- **Images:** the page, thumbnail and raw images are SVG placeholders, sent as `image/svg+xml`.
- **Auto-capture:** with it on, a 6-second fake page-turn cycle sends `motion` events and fires `auto` triggers.
- **Export:** the job ticks up to 100 % in about 3 s. The download is a tiny dummy PDF or an empty ZIP.
- Controls for testing hardware events:
  ```bash
  curl -X POST localhost:8470/mock/pedal     # foot pedal press
  curl -X POST localhost:8470/mock/unplug    # scanner disconnected
  curl -X POST localhost:8470/mock/plug
  ```

## Embedding in foliod

`npm run build` writes `web/dist/` with `index.html`, `favicon.svg` and hashed `assets/*`. The daemon has to:

- serve these files at `/`
- fall back to `index.html` for unknown non-API GET paths
- send `assets/*` with a long-lived cache header, because their names are content-hashed

## Structure

```
web/
  index.html, vite.config.ts, svelte.config.js, tsconfig.json
  public/favicon.svg
  mock/server.mjs              mock daemon
  src/
    main.ts, App.svelte        layout + global keyboard shortcuts
    app.css                    design tokens (CSS variables), buttons, chips, switches
    lib/
      types.ts                 API types (mirror of api.md)
      api.ts                   typed fetch client, one function per endpoint
      store.svelte.ts          reactive app state + SSE wiring + toasts
      i18n.svelte.ts           en/de dictionary, t()
      sound.ts                 WebAudio shutter click (no audio files)
    components/
      TopBar                   brand, device pill (model + fps, red when disconnected)
      ProjectList              projects with cover, page count, rename/delete; click = PUT /api/active
      LiveView                 MJPEG view, flash + source badge on trigger, auto-capture ring
      CaptureBar               big shutter, color/layout chips, auto toggle, page count, export
      PageStrip                page grid: shimmer, error, drag & drop reorder, rotate/re-shoot/delete
      PageViewer               full-screen viewer: original/result, arrows, rotate, crop, reprocess
      CropEditor               4 draggable corners (normalized, TL,TR,BR,BL)
      ExportDialog             PDF (+OCR languages if available) or ZIP (+raw shots), progress, download
      SettingsDrawer           device info, autofocus, calibration wizard, capture settings, defaults, language, sound
      Shortcuts, Toasts, Modal, Icon
```

### Data flow

- **Startup and reconnect.** On start the store opens `EventSource('/api/events')`. Every time the stream opens, including after a reconnect, the UI refetches `status`, the project list and the active project. A dropped daemon, or a stream the daemon closed because the client lagged, is therefore resynchronised automatically, and you see a toast. If the stream ends with an HTTP error (e.g. a proxy 502) the browser gives up, so the store reconnects itself with backoff (1 s … 30 s).
- **Events.** SSE events update the state in place:
  - `page`, `page_updated` and `page_deleted` change the active project's pages.
  - `project` and `project_deleted` change the project list.
  - `status`, `motion` and `export` update their own parts of the state.
- **Cache-busting.** Image URLs get `?v=<rev>`, so a reprocessed page shows its new image right away.
- **Optimistic actions.** Delete, reorder and profile changes update the UI at once; if the request fails they show an error toast and reload the active project.
- **Re-shoot.** It arms the page you want to replace. The next capture from the button or Space sends `{replace: <page>}` (the pedal and auto-capture do not replace). Deleting the armed page disarms it.

## Features

- Live view with a white flash, a shutter click you can mute, and a badge showing what fired the shot (Pedal, Button, Keyboard, Auto or API).
- Auto-capture ring that fills as the page settles after a page turn and turns green when the page is still.
- Profile chips: Color / Gray / B&W / Original and Page / Book (spread). Changing them PATCHes the project, so the server reprocesses its pages.
- Page grid:
  - A shimmer while a page processes and a red tile when processing fails.
  - Drag & drop sends `PATCH {order}`.
  - Hover actions to rotate, re-shoot and delete. On touch devices they are always visible.
- Viewer:
  - Original/Result toggle (Space switches between them).
  - ← / → to change page, R to rotate.
  - Crop editor: *Apply* sends the corners and *Automatic* sends `corners: null`.
  - Reprocess and retry buttons for pages that failed.
- Export: PDF, with OCR languages when the worker has OCR, or ZIP with the processed pages and optional raw shots. A progress bar follows the `export` events (and polls `GET /api/exports/{job}` every 2 s as a fallback) and the file downloads automatically when the job is done.
- Settings: device info, autofocus, a two-step calibration wizard ("clear the mat" → calibrate), auto-capture sensitivity and settle time, default profile for new projects, language (DE/EN) and sound.
- Keyboard shortcuts (press `?` for the overlay):

  | key | action |
  |---|---|
  | Space | capture (in the viewer: original/result; after a mouse click it still captures; a button reached with Tab gets Space as usual) |
  | A | toggle auto-capture |
  | Backspace / Delete | delete the last page (press twice within 3 s) |
  | ← → | previous / next page (viewer) |
  | R | rotate (viewer) |
  | Esc | close the top dialog, cancel crop, close the project drawer, or disarm re-shoot (one per press) |

- Language is German or English. It follows `navigator.language` and you can change it in settings; the choice is stored in `localStorage`.

## API status of UI wishes

| Wish | Status |
|---|---|
| `Page.detected_corners` for the crop editor | ✅ implemented (in `GET /api/projects/{id}` and `page_updated`) |
| `motion.level` semantics (0 still … 1 moving) | ✅ documented in api.md |
| Events for `capture {replace}` | ✅ `page_deleted` for the old pages, then `page` at the same index |
| `trigger.replace` | ✅ implemented |
| Undo for deletes (soft delete) | open; deletes are immediate |
