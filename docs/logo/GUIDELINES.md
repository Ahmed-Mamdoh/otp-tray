# otp-tray: logo guidelines

## 1. The logo

**Idea:** a code tile drops into the tray, because the app catches the code so you don't have to.

| Version | File | Use it for |
|---|---|---|
| Horizontal (primary) | `kit/otp-tray-horizontal.svg` | README header, website, anywhere with width |
| Stacked | `kit/otp-tray-stacked.svg` | Square-ish spaces, splash screens |
| Symbol | `kit/otp-tray-symbol.svg` | 48 px and up |
| Symbol, small cut | `kit/otp-tray-symbol-small.svg` | 16–40 px: tray, favicon, taskbar (heavier tray, bigger tile) |
| App icon | `kit/otp-tray-app-icon.svg`, `kit/otp-tray-app-icon.ico` | Windows app icon, installer, Start menu |
| Reversed | `*-reversed.svg` | Dark backgrounds and Windows dark mode |
| One colour | `*-black.svg`, `*-white.svg`, `*-mono-ffa41b.svg` | Engraving, stamps, single-ink print |
| Web icons | `kit/web/` | favicon.ico, favicon.svg, apple-touch, PWA icons, `head-snippet.html` |

PNG exports are in `kit/png/`.

## 2. Clear space

Keep a free zone of **1 tile** around the logo on every side. A tile is the width of the amber square in the symbol. The zone scales with the logo.

## 3. Minimum size

| Version | Screen | Print |
|---|---|---|
| Horizontal | 96 px wide | 25 mm wide |
| Stacked | 64 px wide | 18 mm wide |
| Symbol | 16 px (use the small cut below 40 px) | 5 mm |

## 4. Colour

| Name | HEX | RGB | CMYK | Pantone (closest) |
|---|---|---|---|---|
| Amber (the code) | `#FFA41B` | 255 164 27 | 0 36 89 0 | 1375 C |
| Ink (the tray, text) | `#1C1C1C` | 28 28 28 | 0 0 0 89 | Neutral Black C |
| White | `#FFFFFF` | 255 255 255 | 0 0 0 0 | — |

Check the Pantone matches against a physical swatch book before you print.

**Approved pairs:** ink and amber on white · white and amber on ink or on Windows dark (`#202020`) · all black on white · all white on dark.

**Accessibility:** amber on white has low contrast (about 2:1). Use it for the tile shape only, never for text or thin lines on white.

## 5. Typography

- **Wordmark:** built from Roboto Regular (Apache 2.0, free for logos), made heavier by hand, with the hyphen replaced by the tilted amber tile. Don't retype it; use the files.
- **UI and docs:** Segoe UI Variable, the Windows system font the app already uses.

## 6. Don'ts

- Don't stretch, rotate, or straighten the tile. The 15° tilt is the motion in the mark.
- Don't use any colours outside the palette, and don't make the tray amber.
- Don't add shadows, outlines, gradients, or glows.
- Don't move the tile or change the spacing in a lockup.
- Don't use the regular symbol below 40 px; use the small cut.
- Don't type "otp-tray" in a font next to the symbol in place of the wordmark file.

## 7. Notes

- **Open item:** the wordmark's extra weight is a 7-unit stroke on the outlined letters. Expand it to filled outlines in a vector editor (Inkscape: Path → Stroke to Path) before you use it for print or cutting.
- **Trademark:** no professional trademark search has been done. Run one before registering the mark.
