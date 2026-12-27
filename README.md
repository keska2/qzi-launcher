# QZI Launcher

A free, fast launcher for Minecraft: Java Edition on Windows 10 and 11, written in Rust.

- Separate profiles with their own version, mods, worlds and settings
- Vanilla, Fabric, Quilt, Forge and NeoForge
- Mods and modpacks from Modrinth and CurseForge
- Import of your own profiles from other launchers, backups and crash diagnosis
- Performance presets based on open-source mods

## Accounts and privacy

- Playing requires a Microsoft account that owns Minecraft: Java Edition. There is no offline or demo mode without an account.
- Sign-in happens on the Microsoft website in your browser (OAuth with PKCE). The launcher never sees your password.
- The refresh token is kept in the Windows Credential Manager. Access tokens are kept only in memory, passed to the game when it starts and hidden in logs.
- Tokens are sent only to Microsoft, Xbox and Minecraft services. The launcher collects no analytics.
- Game files are downloaded from Mojang's servers and checked. The launcher does not redistribute them.

NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.
