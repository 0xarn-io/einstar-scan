# Parts of SolidCraft

The native window in `crates/einstar-app` is built from these crates of SolidCraft
(https://github.com/bherbruck/solidcraft), copied from commit `30ca6959d0`, unchanged but for what is named below:
the interface kit with its theme, icons parser and message catalogue, the window runner, the
camera, and the maths crates they need. `vendor/` holds the versions of egui and winit that
SolidCraft patches; `vendor/README.md` lists its patches.

SolidCraft is licensed MIT OR Apache-2.0: see `LICENSE-MIT`, `LICENSE-APACHE` and `NOTICE`.
egui, winit and solidcore carry their own licence files.

Changed here: the `Cargo.toml` files of the three workspaces, which name fewer crates; and in `crates/ui-kit/src`
- `start_page.rs`, which draws no heading over samples when there are none,
- `prefs_appearance_figures.rs`, whose example text is a scan,
- `prefs_appearance_themes.rs`, one condition: a host that imports no themes (`theme_files_offered`) shows no filter for
  imported ones;

and in `crates/panel-layout/src/geometry.rs`: panels that stand under each other are as high as their content, like
one that stands alone, until their shares are set by hand.

Adapted and not copied: `crates/einstar-app/src/gizmo.rs`, the handle that moves and turns a scan, from
`crates/ui-egui/src/gizmo.rs`. The file says what differs.

Left out on purpose: SolidCraft's name, logo, app icon, brand kit and icon artwork. Those are
under its `LICENSE-BRAND` and may not be used. The icons in `crates/einstar-app` are our own.

## Themes

The window's themes in `crates/einstar-app/themes` are SolidCraft's theme files, copied unchanged from
`crates/look/themes` at the same commit, under MIT OR Apache-2.0. The palettes some of them carry are by others:

| Theme | Palette | Licence |
|---|---|---|
| Gruvbox Dark, Gruvbox Light | Gruvbox by Pavel Pertsev, https://github.com/morhetz/gruvbox | MIT |
| One Dark | Atom One Dark by GitHub Atom, https://github.com/atom/atom | MIT |
| Tokyo Night | Tokyo Night by enkia, https://github.com/enkia/tokyo-night-vscode-theme | MIT |
| Solarized Dark, Solarized Light | Solarized by Ethan Schoonover, https://github.com/altercation/solarized | MIT |
| Nord | Nord by Sven Greb and the Nord contributors, https://github.com/nordtheme/nord | MIT |
| Nosferatu | Dracula by Zeno Rocha and the Dracula Theme contributors, https://github.com/dracula/dracula-theme | MIT |
| Catppuccin Mocha | Catppuccin by the Catppuccin organisation, https://github.com/catppuccin/catppuccin | MIT |
| Okibi, Akari | The Okibi and Akari design system by Kai Evans, https://kaievns.github.io/okibi-akiri-design-system-spec/ | MIT OR Apache-2.0 |
| CGA | The 16 colours of the IBM Color Graphics Adapter | none needed |

All others are SolidCraft's own. "SolidCraft 95" is one of these: a theme made by SolidCraft, here under its own name.
Their icon colours are read under the names of our own icons (`crates/einstar-app/src/themes.rs`).
