# Releases, Updates, and Website Hosting

Limi builds and publishes installable releases for Windows (`.exe`), Linux (`.AppImage`), and macOS (`.dmg` + `.app.tar.gz`) via GitHub Actions, while keeping the website and update proxy in the separate [`H1gor1/Limi-website`](https://github.com/H1gor1/Limi-website) repository on Cloudflare Pages.

## How releases work

The release workflow ([.github/workflows/release.yml](../.github/workflows/release.yml)) runs when you push a version tag `v*` or trigger **Release** manually from GitHub Actions:

1. Verifies that the git tag `vX.Y.Z` matches `version` in `Cargo.toml`.
2. Runs formatting, Clippy (`-D warnings`), unit tests, and `--selftest` on Linux, Windows, and macOS.
3. Compiles release binaries with `LIMI_UPDATE_URL` baked in (defaulting to GitHub Releases if the repository variable is unset).
4. Packages:
   - `Limi-<version>-windows-x86_64-setup.exe` (per-user NSIS installer targeting `%LOCALAPPDATA%\Programs\Limi`)
   - `limi-<version>-windows-x86_64.exe` (executable used by the in-app updater)
   - `Limi-<version>-linux-x86_64.AppImage` (desktop entry + icon bundled; used both for install and in-app update)
   - `Limi-<version>-macos-universal.dmg` (drag-to-Applications disk image containing universal `Limi.app`)
   - `Limi-<version>-macos-universal.app.tar.gz` (compressed universal `Limi.app` used by the in-app updater)
5. Runs `packaging/generate-manifest.py` to generate `latest.json` (schema `1`) and `SHA256SUMS.txt`, then publishes all assets to the GitHub Release.

## Publishing a new version

1. Update `version` in `Cargo.toml` (and commit `Cargo.lock` if changed):
   ```sh
   # Example: version = "0.2.0"
   cargo test --locked --all-targets
   git commit -am "Release v0.2.0"
   git push origin main
   ```
2. Create and push the matching tag:
   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```
3. Wait for `.github/workflows/release.yml` to finish and confirm the release assets and `latest.json` appear under [GitHub Releases](https://github.com/H1gor1/Limi/releases).

## Hosting the site & `/updates/latest.json` on Cloudflare (Free Tier)

The [`H1gor1/Limi-website`](https://github.com/H1gor1/Limi-website) repository uses **Cloudflare Workers with Static Assets** (`wrangler.toml`, `public/`, and `src/worker.js`) to host the static bilingual site plus `/updates/latest.json` and `/download/<platform>`, avoiding Cloudflare R2 credit-card requirements while staying within Cloudflare's free tier (unlimited static asset requests + 100,000 Worker invocations/day).

1. In the **Cloudflare Dashboard**, go to **Workers & Pages** → **Create** → **Import a repository** and select `H1gor1/Limi-website` (Worker name: `limi-website`).
2. Keep the default deployment settings:
   - **Production branch**: `main`
   - **Build command**: *(leave blank)*
   - **Deploy command**: `npx wrangler deploy`
3. Once deployed, open the **Domains** tab → **Add Domain** and bind your custom domain (for example `limi.example.com`).
4. In the **GitHub repository settings** for `H1gor1/Limi` (**Settings** → **Secrets and variables** → **Actions** → **Variables**), create a repository variable:
   - Name: `LIMI_UPDATE_URL`
   - Value: `https://<your-domain>/updates/latest.json`
   Future release builds will bake this custom domain endpoint into every binary; until set, builds fall back to `https://github.com/H1gor1/Limi/releases/latest/download/latest.json`.

## In-app update behavior

- **Startup & background checks**: When **Check for updates automatically** is enabled (default), Limi checks the manifest 3 seconds after launch on a background thread. Manual checks are available under **Settings** → **System** → **Updates**.
- **Integrity & extraction safety**: Downloads must use HTTPS from the manifest host or GitHub Release hosts, are size-bounded, and are verified against SHA-256 before staging. macOS `.app.tar.gz` archives are validated against path traversal and escaping symlinks before extraction.
- **Restart to apply**: Once staged, clicking **Restart to update** (or quitting and reopening Limi later) replaces the AppImage, Windows `.exe`, or macOS `Limi.app` bundle cleanly and relaunches the updated version.
- **Read-only / dev builds**: Unpackaged `cargo run` builds or read-only system installs still notify when a newer release exists and open the download page instead of attempting an in-place swap.

## Optional future code signing

Without paid Apple Developer / Windows Authenticode certificates, macOS Gatekeeper and Windows SmartScreen may show a first-run warning on downloaded binaries. When signing credentials are available later:

- **macOS**: Add the `APPLE_SIGNING_IDENTITY` GitHub Actions secret (plus certificate import steps in `release.yml`) so `packaging/macos/build-bundle.sh` uses `codesign --options runtime --timestamp`.
- **Windows**: Add an Authenticode signing step before running `makensis` and again on the resulting setup `.exe`.
