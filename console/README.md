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

## Offline fonts

The web and desktop builds package Noto Sans and Noto Sans Mono from Fontsource,
plus two small Noto Sans SC and TC variable subsets for the translated interface.
Other Han characters use the system fallback. See [the font license](public/fonts-OFL.txt).

After adding Chinese text, refresh the checked-in subsets with FontTools 4.69.1
and Brotli 1.2.1. Download
[SC](https://raw.githubusercontent.com/google/fonts/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/notosanssc/NotoSansSC%5Bwght%5D.ttf)
and [TC](https://raw.githubusercontent.com/google/fonts/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/notosanstc/NotoSansTC%5Bwght%5D.ttf)
into the same directory, keep the original filenames, then run
`python3 scripts/subset-han.py /path/to/fonts`. Normal builds need no Python or
font downloads outside package installation.

## Component library

Use Tailwind CSS 4 with the Vite plugin. The existing base stylesheet handles
resets. Shared controls use shadcn/ui components in `src/components/ui` with
Radix primitives. The theme maps utilities to the existing light and dark
tokens. Check registry changes with `pnpm dlx shadcn@latest add <name> --dry-run`.
Use the local `@/lib/utils` import for `cn`.

Lucide React supplies action and navigation icons. Channel marks come from
[Lobe Icons](https://github.com/lobehub/lobe-icons) (MIT, © 2023 LobeHub),
imported individually as local SVGs. Use a neutral Lucide symbol when no
matching brand mark is available. The product names and trademarks belong
to their respective owners.
