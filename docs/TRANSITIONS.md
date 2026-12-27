# Albox 4K TV Launcher — Screen Transitions Spec

Shared choreography for transitions between **`Home`**, **`Apps`**, and **`Widgets`** at **`3840 × 2160` (60 fps embedded hardware)**. Mirrors **`UX Spec · Transitions`** on the **`UX Spec`** page in the `Albox Launcher` Penpot file (exportable to PDF).

---

## Global Rules (Invariant Across All 6 Transitions)

- **Persistent top chrome:** Top-left **`Menu button`** (`128, 88`) and top-right **`Status bar`** (`3052, 88`) stay **completely pinned and static** during every transition (never fade, never slide).
- **Persistent wallpaper:** The unmodified **4K wallpaper** stays **completely static** underneath all three screens (no tint flash, no cross-fade).
- **Lightweight GPU motion:** Translate (`y`) and opacity only — no blur transitions, no heavy scale zooms, no shimmer shaders.
- **Recommended timing & easing:**
  - Duration: **`280–320ms`** (`ease-out`, `cubic-bezier(0.22, 1, 0.36, 1)`) for sliding layers; **`200–240ms`** for fading layers.
  - Slight stagger (`40ms`) optional when entering content fades in so exits clear first.
- **Shared element:** **`Quick access`** is the **same row** shared between **`Home`** and **`Apps`** — it physically glides vertically between its Home position (`y = 1736`) and its Apps top position (`y = 364`).

---

## Home ↔ Apps Stagger (overrides the timing above)

The **`All apps`** grid starts **a little after** **`Quick access`**, which feels smoother than moving them together. One **`480ms`** timeline drives Home → Apps, each part easing in and out inside its own window:

| Part | Window |
|---|---|
| Widget row fades out | `0 – 192ms` |
| **`Quick access`** slides up | `96 – 384ms` |
| **`All apps`** slides up (starts `96ms` later) | `192 – 480ms` |

Apps → Home is the exact reverse.

---

## All 6 Screen Transitions

| # | Transition | Outgoing Layers | Incoming / Shared Layers |
|---|---|---|---|
| **1** | **Home → Apps** | **Widget row** fades out (`opacity 1 → 0`) | **Quick access** slides **UP** to top (`y: 1736 → 364`, shared element); **All apps** follows directly beneath it |
| **2** | **Home → Widgets** | **Widget row** + **Quick access** fade out (`opacity 1 → 0`) | **Widgets screen** slides **UP** from bottom edge to top |
| **3** | **Apps → Widgets** | **Quick access** + **All apps grid** fade out (`opacity 1 → 0`) | **Widgets screen** slides **UP** from bottom edge to top |
| **4** | **Apps → Home** | **Quick access** + **All apps** slide **DOWN** (`Quick access` returns `y: 364 → 1736`, `All apps` exits bottom) | **Widget slots** fade in (`opacity 0 → 1`) |
| **5** | **Widgets → Apps** | **Widgets screen** slides **DOWN** off bottom edge | **Quick access** + **All apps grid** fade in (`opacity 0 → 1`) |
| **6** | **Widgets → Home** | **Widgets screen** slides **DOWN** off bottom edge | **Widget slots** + **Quick access** fade in (`opacity 0 → 1`) |

---

## Motion Pairing Matrix (Symmetry Check)

- **Home ↔ Apps (shared-element vertical glide):**
  - Forward (`Home → Apps`): Widgets fade out; Quick access + All apps slide **UP**.
  - Reverse (`Apps → Home`): Quick access + All apps slide **DOWN**; Widgets fade in.
- **Home ↔ Widgets (bottom sheet swap):**
  - Forward (`Home → Widgets`): Home content fades out; Widgets slides **UP**.
  - Reverse (`Widgets → Home`): Widgets slides **DOWN**; Home content fades in.
- **Apps ↔ Widgets (bottom sheet swap):**
  - Forward (`Apps → Widgets`): Apps content fades out; Widgets slides **UP**.
  - Reverse (`Widgets → Apps`): Widgets slides **DOWN**; Apps content fades in.

---

## Implementation Notes (Slint / Embedded TV)

- **Cancelable / interruptible:** If the user switches screens mid-transition (e.g. pressing `Back` or `Home` early), retarget animations smoothly from current `y` / `opacity` rather than snapping.
- **Focus restoration:** Land focus cleanly once the incoming view becomes interactive (never show focus border mid-fade if it causes visual clutter).
- **Zero layout reflow:** Pre-measure row heights (`Quick access` `308px`, `Widget row` `1152px`) and translate via cached GPU layers.
