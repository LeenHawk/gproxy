# gpmux Console

React and TypeScript, built with Vite. The gateway serves it at `/console/`, the
desktop app bundles it. [DESIGN.md](DESIGN.md) describes the interface.

    pnpm install --frozen-lockfile
    pnpm dev            # http://localhost:5173/console/
    pnpm check          # types, lint, translations
    pnpm build          # dist, for the gateway
    pnpm build:app      # dist-app, relative paths for Tauri

`pnpm dev` forwards `/admin/api` to `GPMUX_DEV_BACKEND`, by default
`http://127.0.0.1:8787`.

## Layout

| Path | Content |
| --- | --- |
| `src/api` | Types of the admin API, HTTP and Tauri transport, queries |
| `src/lib` | Draft and merge of the configuration, routes, formats, stores |
| `src/ui` | Controls, dialogs, table, page and state components |
| `src/charts` | Track map, request plot, columns, timeline, meter |
| `src/pages` | One file per page |
| `src/i18n` | One JSON file per language |
| `src/styles` | `tokens.css` holds all colours and sizes |

## Rules

- Register management routes with `routes!` in `gpmux-axum`. The handlers and
  their Rust DTOs define the web and IPC contracts. Run `pnpm generate:api`
  after a change and commit `src/api/generated.ts`. `pnpm check:api` detects
  drift. Use the typed `call` function in pages. `src/api/types.ts` holds view
  aliases and display ordering only.
- Channel fields, choices, credential kinds and secret input names come from
  the compiled channel catalog. Grouping, translated labels and widgets live
  in `src/lib/settings.ts`, `src/i18n` and `src/ui`. Keep JSON entry inside
  Advanced mode.
- Pages change the configuration only through `useDraft().edit`. The review page
  publishes. Enabling a credential is the exception, the gateway publishes it.
- Unknown quantities show a dash. Lists say how far back they reach.
- Only selected things are yellow. A status has a shape and a word.
- The session token stays in `sessionStorage`. The operator token is not stored.

## Translations

`en.json` is the reference. `pnpm check` reports missing or unused texts,
different variables and missing plural forms. To add a language, copy `en.json`,
translate it, and list it in `src/i18n/index.ts`.
