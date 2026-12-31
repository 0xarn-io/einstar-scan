# Parts of SolidCraft

The native window in `crates/einstar-app` is built from these crates of SolidCraft
(https://github.com/bherbruck/solidcraft), copied unchanged from commit `30ca6959d0`:
the interface kit with its theme, icons parser and message catalogue, the window runner, the
camera, and the maths crates they need. `vendor/` holds the versions of egui and winit that
SolidCraft patches; `vendor/README.md` lists its patches.

SolidCraft is licensed MIT OR Apache-2.0: see `LICENSE-MIT`, `LICENSE-APACHE` and `NOTICE`.
egui, winit and solidcore carry their own licence files.

Changed here: only the `Cargo.toml` files of the three workspaces, which name fewer crates.
Left out on purpose: SolidCraft's name, logo, app icon, brand kit and icon artwork. Those are
under its `LICENSE-BRAND` and may not be used. The icons in `crates/einstar-app` are our own.
