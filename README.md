<p align="center"><img src="assets/icon-256.png" alt="QZI Launcher logo" width="128"></p>

<h1 align="center">QZI Launcher</h1>

<p align="center">A free, fast launcher for Minecraft: Java Edition on Windows 10 and 11, written in Rust.</p>

<p align="center">
  <a href="https://github.com/keska2/qzi-launcher/releases/latest"><b>Download</b></a> ·
  <a href="https://qzilauncher.netlify.app">Website</a> ·
  <a href="https://discord.gg/3HJt32q3ZF">Discord</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

## Features

- Separate profiles with their own version, mods, worlds and settings
- Vanilla, Fabric, Quilt, Forge and NeoForge
- Mods and modpacks from Modrinth, and from CurseForge with your own free API key
- Import of your own profiles from Modrinth App, Prism Launcher, MultiMC, CurseForge App, Minecraft Launcher, ATLauncher, GDLauncher, FTB App and Lunar Client
- Backups and crash diagnosis
- Performance presets based on open-source mods, and a renderer choice for every profile
- An icon in Minecraft next to the names of players who use the launcher, without a mod. It can be switched off
- One switch for lighter video settings on crowded servers
- Discord status, which can be switched off

## Install

1. Download `QZI-Launcher-Setup-<version>.exe` from [Releases](https://github.com/keska2/qzi-launcher/releases/latest).
2. Run it. The installer is not code-signed, so Windows SmartScreen may show a warning.
3. Choose two folders: one for the launcher and one for Minecraft.
4. Sign in with Microsoft, create a profile and play.

You need Windows 10 or 11, the Microsoft Edge WebView2 Runtime (the installer offers its download page if it is missing) and a Microsoft account that owns Minecraft: Java Edition.

GitHub shows the SHA-256 checksum next to each file in a release. To check your download, run this in PowerShell and compare:

```powershell
Get-FileHash .\QZI-Launcher-Setup-1.1.0.exe
```

## Updates and your files

The launcher tells you at start when there is a new version. It installs only after you click Update, and profiles, worlds, mods and settings stay as they are.

Settings are in `%USERPROFILE%\.qzi-minecraft`. Profiles, worlds and game files are there too, unless you choose another Minecraft folder. Uninstalling keeps them.

## Accounts and privacy

- Playing requires a Microsoft account that owns Minecraft: Java Edition. There is no offline or demo mode without an account.
- Sign-in happens on the Microsoft website in your browser (OAuth with PKCE). The launcher never sees your password.
- The refresh token is kept in the Windows Credential Manager. Access tokens are kept only in memory, passed to the game when it starts and hidden in logs.
- Tokens are sent only to Microsoft, Xbox and Minecraft services. The launcher collects no analytics.
- The icon next to player names needs a small server of ours. While you play, it gets a shortened hash of your player ID, but no name and not the server you play on. Anyone who knows your player ID can check whether you are playing through the launcher. Switch it off in Settings > Integrations. See the [privacy policy](https://qzilauncher.netlify.app/privacy.html).
- Game files are downloaded from Mojang's servers and checked. The launcher does not redistribute them.

## Help

Ask on [Discord](https://discord.gg/3HJt32q3ZF) or [open an issue](https://github.com/keska2/qzi-launcher/issues/new/choose). For security problems, see [SECURITY.md](SECURITY.md).

## Build

1. Install Rust with the `x86_64-pc-windows-gnu` toolchain, then run `rustup component add llvm-tools`.
2. Run `powershell -ExecutionPolicy Bypass -File build.ps1`.

`dist` then contains the installer, a portable copy, the source ZIP and an example update manifest.

Test with `cargo test --release`. `tests::rpc` and `tests::web` in `src/main.rs` drive the real backend; see their comments.

## Credentials for optional services

| Service | Where | Setting |
| --- | --- | --- |
| Microsoft sign-in | Once, by the publisher: Azure app registration (personal accounts, desktop redirect `http://localhost`), then approval at https://aka.ms/mce-reviewappid | `CLIENT_ID` in `src/auth.rs` |
| CurseForge | https://console.curseforge.com | API key |
| Icon next to player names | Once, by the publisher: https://dash.cloudflare.com, then `npm install` and `npx wrangler deploy` in `online` | `ONLINE` in `src/badge.rs` |
| Discord status | Once, by the publisher: https://discord.com/developers/applications | `APP`, `INVITE` and `SITE` in `src/discord.rs` |

Never publish a build that contains a CurseForge key. If you publish a changed version, register your own Microsoft and Discord applications and use their IDs, and run your own copy of the server in `online`.

## Release

Create a GitHub release in `keska2/qzi-launcher` with the tag `v<version>` and attach `QZI-Launcher-Setup-<version>.exe` from `dist`. Do not rename the file: the launcher and the website read the version from its name. The highest version wins; drafts and pre-releases are ignored. The text of the release is shown next to the Update button on Home.

To use another host, set Settings > Updates > Update address to the HTTPS address of a manifest like `update-manifest-example.json`.

## Layout

- `src/main.rs` window, commands and local file access for the interface
- `src/net.rs` HTTP, cache and download manager
- `src/game.rs` versions, loaders, Java, installation, launch and console
- `src/content.rs` Modrinth and CurseForge
- `src/mods.rs` mod manager and QZI Boost
- `src/packs.rs` modpacks, export and backups, `src/launchers.rs` QZI Import
- `src/render.rs` backend of the launcher window (Vulkan, Direct3D 11, software), `src/graphics.rs` renderer of Minecraft per profile, `src/perf.rs` measurements
- `src/ready.rs` reading files ahead, `src/tune.rs` cures after crashes and settings for crowded servers
- `src/badge.rs` the QZI icon next to player names: `ingame` is the Java agent started with Minecraft (`ingame/build.sh`), `online` the Cloudflare Worker that knows who is playing
- `src/discord.rs` Discord status and `qzi-launcher://join/` links
- `src/diag.rs` diagnostics, `src/auth.rs` accounts and skins, `src/servers.rs` servers, `src/system.rs` hardware, storage and updates
- `ui` interface (`app.js` core and motion, `library.js` library and import, `tools.js` performance and settings, `pages.js` the rest), `installer` setup program, `tools/icon.py` icon and Windows resources

## Rendering

The window is drawn by WebView2 through ANGLE. Automatic takes Direct3D 11 first, because Chromium can use the DirectComposition path of Windows only with it, then Vulkan, then software. Vulkan can be chosen in the settings; the launcher then asks the graphics driver for it in a separate process and checks which driver really draws. A backend that fails is skipped until the driver changes. `--safe-mode` starts with software rendering and without animations.

Minecraft's own renderer is chosen for each profile: at the top of the profile page or in QZI Boost. Before Minecraft 26.2 Vulkan means VulkanMod, which replaces Sodium. From 26.2 the game has its own Vulkan renderer and Sodium stays.

## License

QZI Launcher is free software under the [GNU General Public License, version 3](LICENSE). It comes without any warranty. Libraries it uses have their own licenses, listed on the [licenses page](https://qzilauncher.netlify.app/licenses.html).

NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.
