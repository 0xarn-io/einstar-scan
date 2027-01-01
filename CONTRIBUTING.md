# How the work is done here

Einstar Scan is made by one person, the owner, with many AI sessions at once. This page says how that goes, and how you
can take part.

## Taking part

- **Something is wrong, or missing?** Open an [issue](../../issues). Everybody can read it: leave out keys, names and
  scans of people. What could be misused goes [another way](SECURITY.md).
- **You want to change something?** For more than a small repair, open an issue first, so that nobody does it twice. Then
  make a pull request with one thing in it. Say what you tried, and whether with a scanner and which graphics card.
- What you contribute is under the licence of the rest, MIT OR Apache-2.0.
- Be careful with the scanner: what stands under [Never](#never) holds for everybody.

## Who does what

- **The owner** decides what is built and how it should feel, tries each version, and says what is wrong.
- **The coordinator**, one session, splits the work up, puts the pieces together, tests the whole, installs it, and alone
  commits, tags, pushes and makes releases.
- **The other sessions** each have one area, such as tracking, the window or projects. They work in a copy of the newest
  version and hand over a list of changed files.

## A piece of work

1. Copy the newest version and build it there: `cargo build --release`.
2. Make the smallest change that does the job. Match the code around it. Put larger new parts into files of their own, so
   that pieces from several sessions fit together.
3. Run the tests of what you touched. Say what you did not try.
4. Write what the owner will notice into [CHANGELOG.md](CHANGELOG.md), in plain words.
5. Hand it over early and small. The coordinator runs all tests once for each version.

## Never

- Write to the scanner's memory, calibration or firmware, or restart it.
- Leave the scanner's lights on.
- Change or delete anybody's scans. Work on copies.
- Use SolidCraft's name, logo or icon artwork, or get around EXStar's licence checks.
- Put keys, names or other personal details into files.

## Code by others

It needs a licence that allows it, such as MIT, Apache-2.0 or BSD, and a line in [NOTICE](NOTICE). Parts of SolidCraft go
into `vendor/solidcraft`; what was changed there is listed in
[its README](vendor/solidcraft/README.md).

## Checks and tests

- `cargo test --release` runs all tests. They need a graphics card, but no scanner.
- `powershell -ExecutionPolicy Bypass -File tools/checks.ps1` builds the program and runs those that need no graphics card.

## A new version

1. Raise `version` in `crates/einstar-probe/Cargo.toml` and `crates/einstar-app/Cargo.toml`.
2. Give the version its section in the changelog: `## 0.6.0 (2 January 2027)`.
3. Commit, tag it `v0.6.0`, and push both.
4. `powershell -ExecutionPolicy Bypass -File tools/release.ps1 0.6.0` packs it and shows the notes. With `-Create` it makes
   the release.
