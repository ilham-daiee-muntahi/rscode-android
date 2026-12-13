---
name: RSCode
description: Visual Studio Code, rebuilt in Rust
colors: {
  accent: "#f3632f", accent-hover: "#e0541f", ink: "#1f0e06",
  page: "light-dark(#ffffff, #121314)", fg: "light-dark(#606060, #bfbfbf)", strong: "light-dark(#202020, #ffffff)",
  line: "light-dark(#e2e2e5, #2a2b2c)", hover: "light-dark(#00000014, #ffffff14)" }
typography:
  display: { fontFamily: "Noto Sans Variable, system-ui, sans-serif", fontSize: "48px", fontWeight: 700 }
components:
  button-primary: { backgroundColor: "{colors.accent}", textColor: "{colors.ink}", rounded: "6px", height: "44px" }
  button-primary-hover: { backgroundColor: "{colors.accent-hover}" }
  button-secondary: { backgroundColor: "{colors.page}", textColor: "{colors.strong}", rounded: "6px", height: "44px" }
  button-secondary-hover: { backgroundColor: "{colors.hover}" }
---

# Design System: RSCode

## Overview

One left-aligned column in `src/routes/index.tsx`: the app icon, the tagline as the one `h1`, a download button per platform, a screenshot of the editor, and the legal line. Nothing else.

The page follows the visitor's system theme (`color-scheme: light dark`): colors are `light-dark()` pairs from VS Code's default themes, Light 2026 and Dark 2026 (upstream `extensions/theme-defaults/themes/2026-light.json` and `2026-dark.json`), and the screenshot swaps between `port/assets/screenshot-light.png` and `port/assets/screenshot.png` with `prefers-color-scheme`.

## Colors

- **Icon Orange** (`accent`, `accent-hover` on hover), from `port/assets/icon.png`: only the download button of the visitor's platform. Its text is **Burnt Ink** (`ink`), because white on `accent` is 3.2:1.
- **Page** (`page`) the background, **Text** (`fg`) the legal line, **Strong** (`strong`) the heading and button labels, **Rule** (`line`) the screenshot border, **Hover** (`hover`) the secondary button hover.

## Components

- **Download button** (`DownloadAction`): every platform is a secondary button with a 1px border of `fg` at 25%. The `detected` variant (from `data-platform`, which the head script built from `platformOf` in `src/platform.ts` writes before first paint) moves the visitor's platform first, fills it with `accent`, swaps its platform icon for `download` and prefixes "Download for".
- **Icons**: `@vscode/codicons` SVGs and two local ones (`src/icons/apple.svg`, `src/icons/windows.svg`), drawn as CSS masks by `Icon` in `src/icon.tsx`, so they take `currentColor`.
- **Focus**: 2px `strong` outline, 2px offset (`:focus-visible` in `src/styles.css`).

## Do's and Don'ts

- **Do** keep the line "Not affiliated with Microsoft. Visual Studio Code is a trademark of Microsoft." on the page.
- **Do** retake both screenshots together, with the same window, folder and file, so the two themes show the same editor.
- **Don't** draw a mark for RSCode, and don't show a Microsoft or VS Code logo.
- **Don't** put `accent` on a second thing.
