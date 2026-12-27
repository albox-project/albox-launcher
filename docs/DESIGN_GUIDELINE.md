# Albox 4K TV Launcher — Design Guideline

Shared visual system for the Albox TV launcher and companion apps at **`3840 × 2160` (16:9 UHD, 10-foot viewing distance)**. Mirrors the `Albox UX/UI` Penpot project:

- **`Albox Components`** (shared library, `111` components + tokens): `Design Guideline`, `Icons`, `Core Components`, `Settings Components`, `Widget Components`
- **`Albox Launcher`**: `Launcher Home` (`7` boards), `Launcher Apps` (`7` boards), `Launcher Widgets` (`5` boards), `Widget States` (`5` showcase boards / `25` components), `UX Spec` (`3` boards)
- **`Albox Settings`**: `Settings Screens` (`9` boards), `UX Spec` (`1` board)

## Guiding Principles

- **Lightweight rendering:** Flat solid fills and cached colors — no heavy blur or shimmer shaders on embedded TV hardware.
- **One amber accent:** `#F5A524` (`Amber Signal`) is reserved strictly for active focus, toggles, primary highlights, and the brand signal.
- **Fewer words, clearer symbols:** Sentence case, concise plain labels, symbol-first hints.
- **Strict `4px` grid:** All margins, gaps, component sizes, and border radii are multiples of `4px`.
- **Single source of truth:** Reuse shared components (`Albox Components`), canonical icons (`Icons` page), and semantic tokens (`primitives` → `semantic` → `modes/dark` / `modes/light`).

---

## 1. Color Tokens

### Dark Theme (`modes/dark` — default)

| Token | Hex | Role |
|---|---|---|
| `Obsidian Base` (`color.bg.canvas`) | `#0B0E14` | App canvas, backdrop scrim, dark ink on amber buttons |
| `Smoked Glass` (`color.bg.surface`) | `#141922` | Sidebar, widgets, HUD pills (`0.66–0.94` opacity where translucent) |
| `Slate Elevated` | `#1E2532` | Focused list row, popup menu surface, skeleton placeholders |
| `Slate Divider` (`color.border.subtle`) | `#2A3342` | Subtle structural hairline |
| `Alabaster Ink` (`color.text.primary`) | `#F4F6FA` | Primary text, clock, date, light icons |
| `Slate Muted` (`color.text.muted`) | `#9AA4B2` | Secondary labels, inactive items, hints |
| `Amber Signal` (`color.accent.signal`) | `#F5A524` | Active focus, favorite star, toggle, brand accent |

### Light Theme (`modes/light`)

| Token | Hex | Role |
|---|---|---|
| `Mist Base` | `#EEF1F6` | Canvas |
| `Frosted White` | `#FFFFFF` | Surface |
| `Cloud Elevated` | `#E3E8F0` | Active row |
| `Silver Divider` | `#CBD3DF` | Hairline |
| `Charcoal Ink` | `#11161F` | Primary text |
| `Slate Secondary` | `#525F73` | Muted text |
| `Amber Deep` | `#D98600` | Accent |

### Status & Badge Colors

| Meaning | Hex | Usage |
|---|---|---|
| Running app | `#34D399` | Top-left dot (`20px` rest / `24px` focused) with `3px #0B0E14@65%` outer ring |
| Favorite app | `#F5A524` | Top-right star inside `#0B0E14@52%` circular badge (`42px` rest / `48px` focused) — grouped first in **Quick access only** (`favorites, recent, frequent`); **All apps** keeps its natural order |

### App Tile Palette (Cinema-grade flat fills)

`App A` `#2E6DA4` · `App B` `#B8533E` · `App C` `#6F4A9E` · `App D` `#A63A48` · `App E` `#454E5E` · `App F` `#266F6B` · `App G` `#A87B28` (all with `#F4F6FA` label ink).

---

## 2. Typography — `Plus Jakarta Sans`

| Role | Size | Weight | Usage |
|---|---|---|---|
| Display title | `64px` | Bold (700) | Screen & drawer headings |
| Clock & focus | `52px` | Medium (500) | Focused tile labels, primary clock displays |
| Section heading | `44px` | SemiBold (600) | `Apps`, `All apps`, `Quick access` |
| Status bar date / time | `42px` | Medium (500) / Bold (700) | `Sat 26 Dec` (500) + `18:19` (700) |
| Body & list row | `36px` | Medium (500) | Settings rows & descriptions |
| Hint & caption | `28px` | Regular (400) | Subtitles, hints & timestamps |

---

## 3. 4K Layout & `4px` Grid Math (`3840 × 2160`)

- **Overscan-safe margins:** `128px` horizontal, `88px` vertical
- **Content span:** `3584px` (`6 × 544 + 5 × 64`)
- **App columns (`x`):** `[128, 736, 1344, 1952, 2560, 3168]` (`colGap: 64px`, `pitchX: 608px`)
- **App tile (rest):** `544 × 308px` (`r = 24px`)
- **Home widget slots (3 × 1:1):** `1152 × 1152px` at `y = 320`, `x = [128, 1344, 2560]` (each spans flush over 2 app tiles + 1 gap)
- **Home app row:** `y = 1736px` (`"Apps"` heading at `y = 1624px`)
- **Grid row gaps:** `72px` (Grid), `96px` (compact lists)
- **Side menu overlay / Navigation drawer:** `960 × 2160px` left-anchored panel (shared across `Albox Launcher` and `Albox Settings`)
- **Border radius scale:** Pill `56px` · Widget `36px` · Tile `24px` · Row / Menu item `16px` · Popup menu `20px`

---

## 4. Focus Language & Scale Ratios

Cards scale **uniformly** from center (all children, text, radii, and icons scale together). Buttons **never scale** on focus — they highlight with `#F5A524` and `#0B0E14` dark ink. No focus rings on app tiles.

| Element | Rest size | Focused size | Scale ratio | Visual treatment |
|---|---|---|---|---|
| **App card** (`Home` & `Grid`) | `544 × 308` | `640 × 364` | **`1.18×`** | Uniform scale (`+48 H / +28 V`), deep shadow, no ring |
| **Widget card** (`Home` 1:1) | `1152 × 1152` | `1152 × 1152` | **`1.00×`** | No scale — `8px #F5A524@92%` border stays visible on both L1 and L2 inner focus |
| **Widget slot** (`Launcher Widgets` page) | `1152 × 648` | `1152 × 648` | **`1.00×`** | No scale — `8px #F5A524` solid (attached) / `6px` dashed (empty `+` slot) |
| **Buttons** (`Icon` & `Action`) | exact rest | exact rest | **`1.00×`** | Highlight only: `#F5A524` fill + `#0B0E14` ink + soft amber glow |
| **Settings list row** | full width | full width | **`1.00×`** | `#1E2532` elevated fill, `8px` left `#F5A524` bar & `3px` hairline |

---

## 5. Core & Widget Components (`Albox Components`)

### Core Components (`Core Components` Page)

- **App cards:** `App card`, `App card · Icon`
- **Status bar:** `Status bar` (with icons) and **`Status bar / Date & time`** (`452 × 112px`, no icons)
- **Action button:** `Button / Wide · Unfocus` / `Focus`
- **Circular icon buttons:** `Icon Button / sm | md | lg · Rest | Focus`
- **Popup menus:** `Popup / Menu`, `Popup / Menu item · Rest | Focus`, `Popup / Active slot` (label-less surface + `6 × 52px` amber bar), `Popup / Chevron down | up` (Option B reference), and **8 seamless Option A bubbles** (`Popup bubble / 1..4 items · Tip up | Tip down`, `480 × (116/208/300/392)` body + `40 × 20px` integrated tip, zero seam border)

### Generic Circular Icon Buttons (center any icon inside parent)

| Component | Diameter | Typical icon size | States (`1.00×`, no scale) | Usage |
|---|---|---|---|---|
| `Icon Button / sm` | `88 × 88px` | `44 × 44px` | `Rest` / `Focus` | Prev, Next, secondary media controls |
| `Icon Button / md` | `104 × 104px` | `52 × 52px` | `Rest` / `Focus` | Play, Pause, primary media control |
| `Icon Button / lg` | `112 × 112px` | `56 × 56px` | `Rest` / `Focus` | Menu, Back, top HUD buttons |

- **`Rest`:** `#232B38` fill, `2px #F4F6FA@22%` inner hairline, `#F4F6FA` icon, no glow.
- **`Focus`:** `#F5A524` fill, `2px #F4F6FA@40%` inner hairline, `#0B0E14` icon, dual shadow (`y:10 blur:24 #000@40%` + `y:0 blur:20 #F5A524@36%`).

### Generic Action Button (`Button / Wide`)

- **`340 × 96px`**, `r = 48px`, centered `34px` SemiBold label (`Action`).
- **`Rest` (`Unfocus`):** `#1E2532` fill, `2px #F4F6FA@22%` hairline, `#F4F6FA` ink.
- **`Focus`:** `#F5A524` fill, `#0B0E14` ink, drop shadow (`y:12 blur:28 #000@44%`).

### Widget Components (`Widget Components` Page — `35` components)

- **Media controls (`6`):** `Media control / Prev` (`88px`), `Pause` (`104px`), `Next` (`88px`) × `Rest` / `Focus`. Pause bars sit centered at `x = 34, 58, y = 34` (zero jump on focus).
- **Widget badges (`6`):** `Widget badge / Warning`, `Error`, `Empty`, `Disconnected`, `Nothing playing`, `Media disc` (`280 × 280px`).
- **Weather icons (`7`):** `Weather / Sunny`, `Cloudy`, `Rainy`, `Snowy`, `Windy`, `Stormy`, `Foggy` (100% opaque solid fills — no double-alpha overlap seams).
- **Rows, bars & slots (`9`):** `Widget / Empty slot` (`1152 × 1152px`), `List item`, `List item · Active`, `List item · Loading`, `Metric bar`, `Metric row`, `Metric row · Loading`, `KV row`, `KV row · Loading`.
- **Small widget buttons (`2`):** `Widget button / sm · Rest`, `sm · Focus` (blank surfaces; labels placed per widget).
- **Equalizer keyframes (`5`):** `Equalizer / Frame 1–4`, `Paused` (`36 × 32px` sprites for lightweight loop animation).

### Status Bar (`Status bar`)

macOS-style single-line pill (`h = 112px`, `r = 56px`, `#141922@84%`, `2px #F4F6FA@18%`, right-aligned to `x + w = 3712, y = 88`):
- **Outer padding:** `48px` left / right.
- **Icons (`52 × 52px`):** `32px` gap (`BT` → `WiFi` → `Ethernet`).
- **Divider:** `2 × 52px`, symmetric **`36px` gap** on both sides.
- **Date & Time (`42px`):** `Sat 26 Dec` (Medium 500) + **`24px` gap** + `18:19` (Bold 700). `auto-width` text layers (never wrap).
- **Dynamic widths:** `Status bar / Date & time` (`Clock only`) `452px` · `BT + WiFi` `660px` · `BT + WiFi + Ethernet` `744px`.

### Widget State Components (`Albox Launcher → Widget States` Page)

Each of **Weather**, **Calendar**, **Audio**, **System**, and **Network** ships as **5 standalone `1152 × 1152px` components** (**25 total**) ready to place directly on Home:
`Loaded` · `Loading` (static flat skeletons) · `Empty` · `Error` (`Retry` action) · `Overflow` (elided long titles; `Calendar` & `System` use `Widget button / sm · Rest`, `Network` overflow is read-only).

- **Unified Error layout (all 5):** `80, 76` kicker · `496, 304` `160 × 160` icon · `120, 528` `48px` Bold title · `160, 608` `28px` subtext · `406, 768` button.
- **Empty-with-button layout (`Weather`, `Network`):** Matches the Error layout coords (`2px #2A3342` border).
- **Buttonless Empty layout (`Calendar`, `Audio`, `System`):** `496, 330` badge · `88, 576` `52px` SemiBold title · `88, 660` `32px` subtext.

---

## 6. Press-and-Hold Action Menus

Unified seamless Option A bubble (`Popup bubble / 1..4 items · Tip up | Tip down`, `r = 20px`, `#1E2532`, `2px #F4F6FA@18%`, drop shadow, `6px #F5A524` left active bar, zero seam border between tip and body; `480 × 320px` total for 3 items including the `20px` tip):

- **Unified placement rule (`Launcher Widgets` & `Launcher Apps`):**
  - **No dim scrim** behind other apps (the grid and wallpaper stay bright).
  - **Horizontally centered** on the focused owner card (`menu.centerX = focusedCard.centerX`, clamped inside `128..3712px` overscan margins if near a screen edge).
  - **Default (below):** `focusedCard` → **`8px` gap** → seamless **`Popup bubble` (`Tip up`)** pointing **at the card** (bubble body starts `28px` below `focusedCard.bottom`).
  - **Bottom row (not enough space below):** seamless **`Popup bubble` (`Tip down`)** above pointing **at the card** → **`8px` gap** → `focusedCard` (bubble body ends `28px` above `focusedCard.top`).
- **Apps Grid (`Launcher Apps`):**
  - **Quick access (favorite):** `Start` · `Remove from favorite` · `Stop`
  - **Quick access (non-favorite):** `Start` · `Add to favorite` · `Stop`
  - **All apps:** `Start` · `Add to favorite` · `Stop`
- **Widgets (`Launcher Widgets`, attached slot):** `Change` · `Reorder` · `Remove`

---

## 7. Icon Pack (`Albox Components → Icons` — `Albox TV Icon Set`)

**34 canonical `96 × 96px` icons** (`24 × 24` logical grid × 4, `8px` uniform stroke, original Unlicense vectors, `6`-column grid):

- **Row 1 (Connectivity):** `bluetooth`, `wifi`, `ethernet`, `volume-high`, `volume-mute`, `cloud` *(server cloud)*
- **Row 2 (Navigation):** `menu`, `home`, `apps-grid`, `settings` *(8-tooth gear)*, `chevron-down`, `chevron-up`
- **Row 3 (Media & UI):** `play`, `pause`, `skip-back`, `skip-forward`, `grip-drag`, `check`
- **Row 4 (Widgets):** `media`, `weather`, `plus`, `clock`, `calendar`, `system`
- **Row 5 (Widgets & Misc):** `photos`, `radio`, `notes`, `chevron-left`, `chevron-right`, `star`
- **Row 6 (Network & Signal):** `cloud-off`, `wifi-weak`, `wifi-fair`, `wifi-strong` *(replaces deprecated `wifi-off`)*
