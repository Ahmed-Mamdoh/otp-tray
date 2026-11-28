# 0002 - Flyout UI

Status: accepted (visual and RAM checks pending owner, see report)

## Decision

Vanilla TypeScript, no framework, no icon font (four inline SVG icons). One
window, label `flyout`, 360 px wide, height follows the content (max 480, the
UI reports it through `fit_flyout`). Mica on Windows 11 (build >= 22000),
solid theme colour otherwise. Strings in `src/shared/strings.ts`.

## Visual references

FluentFlyout (Mica, rounded 8 px), PowerToys tray flyout, EarTrumpet panel.
Segoe UI Variable, Windows accent via the `AccentColor` system colour (fallback
`#0067c0`), 8 px radius.

## modern-web-guidance references used

- `dark-mode`: `<meta name="color-scheme">`, `color-scheme: light dark` on
  `:root`, tokens with `light-dark()`. Follows Windows through
  `prefers-color-scheme` with no JS.
- `css`: design tokens as custom properties; logical properties only
  (`padding-inline`, `inline-size`, `border-block-end`, ...) so RTL mirrors.
- `viewport-aware-dropdowns` / `dialog` were looked at; not used: the flyout is
  its own OS window positioned by `tauri-plugin-positioner`, not an in-page
  popover.
- Relative time: `Intl.RelativeTimeFormat` (Baseline). The Temporal guides
  (`calculate-event-differentials`) were skipped: not needed for "2 min. ago".

## Security

`withGlobalTauri: false`, npm `@tauri-apps/api` imports. Strict CSP (see
`tauri.conf.json`); `devCsp` additionally allows the Vite dev server and its
HMR websocket. Capability scoped to windows `flyout` and `setup` with
`core:default` + `core:event:default` only. Esc goes through the app's own
`hide_flyout` command (it must start the destroy timer), so no
`core:window:allow-hide` is needed. Codes are never in the window title, a log
line or an attribute.
