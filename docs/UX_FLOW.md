# Albox 4K TV Launcher — UX Flow Spec (Home & Apps)

Scope: **Home screen** and **Apps screen** remote-control (D-pad) UX behavior. Mirrors `UX Spec · Home screen` and `UX Spec · Apps screen` on the **`UX Spec`** page (`1–2 / 3`, alongside `UX Spec · Transitions`) in the `Albox Launcher` Penpot file (exportable to PDF).

---

## 1. Home Screen (`Launcher Home`)

### Remote Key Mapping

| Focus zone | Key | Action | Edge case / note |
|---|---|---|---|
| **App row** (`App A..F`) | `Left` / `Right` | Move focus across the 6 tiles in the row | Stops at `App A` (left) and `App F` (right); no wrap |
| **App row** | `Up` | Move focus to the nearest **populated** widget slot above | Empty widget slots are skipped; if all 3 slots are empty, focus moves to **`Menu button`** |
| **App row** | `Down` | No-op | Home app row does **not** open Apps Grid (entry is `Menu → Apps`) |
| **App row** | `OK` | Launch focused app | Shows launch feedback / transitions to app |
| **App row** | `Back` | No-op | Already at root screen |
| **App row** | `Home` | Keep focus on `App A` (fallback chain below) | Closes Side menu if open |
| **Widget card (L1)** | `Left` / `Right` | Move focus between **populated** widget slots | Skips empty slots |
| **Widget card (L1)** | `Up` | Move focus to **`Menu button`** | — |
| **Widget card (L1)** | `Down` | Move focus back down to the **App row** | Restores last focused app tile (or `App A`) |
| **Widget card (L1)** | `OK` | Enter **Level 2 (inner focus)** inside the widget | Card stays `1.00×` (no scale), **`8px #F5A524@92%` border stays visible** |
| **Widget card (L1)** | `Back` | Move focus down to **App row** | — |
| **Widget inner control (L2)** | `Left` / `Right` | Move between controls (`Prev` ↔ `Pause` ↔ `Next`) | Controls stay fixed size (`1.00×`), highlight `#F5A524` only |
| **Widget inner control (L2)** | `OK` | Trigger focused control (previous / play-pause / next) | Does **not** exit L2 |
| **Widget inner control (L2)** | `Back` | Exit L2 back to **Widget card (L1)** | Keeps `8px #F5A524@92%` card border visible on L1 |
| **Menu button** | `OK` | Open **`Side menu overlay`** (`960 × 2160px`: `Home`, `Apps`, `Widgets`, `Settings`) | Button never scales (`1.00×`), `#F5A524` highlight |
| **Menu button** | `Down` | Move focus to first populated widget, else `App A` | Same fallback chain as `Home` key |
| **Menu button** | `Back` | Restore previous focus on Home | — |
| **Side menu overlay** | `Up` / `Down` | Move between `Home`, `Apps`, `Widgets`, `Settings` | Active item shows `6px` left `#F5A524` bar |
| **Side menu overlay** | `OK` | Navigate to selected section (closes overlay) | `Settings` opens the standalone system app |
| **Side menu overlay** | `Back` / `Menu` (`M`) | Close overlay and restore prior focus | — |

### Home Key Fallback Chain
1. First app tile (**`App A`**)
2. First populated widget slot (**`Media widget`**)
3. **`Menu button`**

### Empty & Status Rules
- **Empty widget slots:** Quiet dashed placeholders, non-focusable, skipped by D-pad.
- **No widgets attached:** Full wallpaper breathes behind 3 dashed slots; `Up` from App row jumps straight to `Menu button`.
- **No apps available:** Show `"No apps available"` centered in the row slot; `Menu button` remains focusable.

---

## 2. Apps Screen (`Launcher Apps`)

Entry: **`Menu → Apps`**. Two vertical sections: **Quick access** (top single row, max 6 tiles) and **All apps** (scrollable 6-column grid below).

### Section & Ordering Rules
- **Quick access:** Ordered by `launcher.quick_access.order` (default `"favorites,recent,frequent"`, no duplicates, max 6 tiles; invalid parsing falls back to the default). **Favorites stay grouped together first** (`App A ★`, `App B ★`, …).
  - `launcher.quick_access.show_favorites`: default `true`
  - `launcher.quick_access.show_recent`: default `true`
  - `launcher.quick_access.show_frequent`: default `false`
  - `launcher.quick_access.order`: default `"favorites,recent,frequent"` (invalid parsing → use default)
  - If all three `show_*` options are `false`, fall back to showing **Favorites and Recent**.
- **All apps:** Natural app order (favorites are **not** regrouped here).
- **Tile badges:**
  - **Running dot (`#34D399`):** top-left corner on any running app in both sections.
  - **Favorite star (`#F5A524`):** top-right circular pill on any favorited app in both sections.

### Remote Key Mapping

| Focus zone | Key | Action | Edge case / note |
|---|---|---|---|
| **Quick access row** | `Left` / `Right` | Move across tiles in row | Stops at row edges |
| **Quick access row** | `Up` | Move focus to **`Menu button`** | — |
| **Quick access row** | `Down` | Move to same column in **All apps** Row 1 | Clamps to last tile if row is short |
| **All apps grid** | `Left` / `Right` | Move across columns (`6` per row) | Stops at row edges |
| **All apps grid** | `Up` | Previous row; from Row 1 moves to **Quick access** | Scrolls viewport up if needed |
| **All apps grid** | `Down` | Next row | Scrolls grid smoothly; stops at last row |
| **Any app tile** | `OK` | Launch focused app | — |
| **Any app tile** | `Hold OK` | Open **Action menu** for that tile | No dim scrim; menu centered on owner card with arrow pointing at card |
| **Any app tile** | `Back` | Return to **Home screen** | — |
| **Any app tile** | `Home` | Return to **Home screen** (fallback chain) | — |
| **Action menu** | `Up` / `Down` | Move between menu options | Active row shows `6px` left `#F5A524` bar |
| **Action menu** | `OK` | Execute action & close menu | State updates immediately (badges / Quick access regroup) |
| **Action menu** | `Back` | Close menu, keep focus on same tile | No action taken |
| **Action menu** | `Home` | Close menu and go to **Home screen** | — |

### Press-and-Hold Action Menu Options

| Context | Options (top to bottom) |
|---|---|
| **Quick access — favorite app** | `Start` · `Remove from favorite` · `Stop` |
| **Quick access — non-favorite app** | `Start` · `Add to favorite` · `Stop` |
| **All apps — non-favorite app** | `Start` · `Add to favorite` · `Stop` |

*(If an app in All apps is already favorited, the middle item toggles to `Remove from favorite`.)*

### Unified Popup Menu Placement Rule
1. **No dim scrim** behind other apps (keep the grid and wallpaper bright).
2. **Horizontally centered** on the focused owner card (`menu.centerX = focusedCard.centerX`, clamped inside `128..3712px` overscan margins near edges).
3. **Seamless Option A bubble (`Popup bubble / 3 items`):** `480 × 320px` total including its integrated `20px` tip (zero seam border between tip and body).
4. **Default (below):** `focusedCard` → **`8px` gap** → seamless **`Tip up`** bubble pointing **at the card** (bubble body starts `28px` below `focusedCard.bottom`).
5. **Bottom row (not enough space below):** seamless **`Tip down`** bubble above pointing **at the card** → **`8px` gap** → `focusedCard` (bubble body ends `28px` above `focusedCard.top`).
