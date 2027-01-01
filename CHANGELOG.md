# QZI Launcher 1.1.0

- See who plays through QZI Launcher: the QZI icon stands in front of their name in the player list and above the head. It is built into the launcher, so there is no mod to install. For Minecraft 1.21.11 with Fabric or Vanilla, with a switch in Settings > Integrations
- Faster first start: the files of the profile you played last, its mods and everything Fabric prepared are read ahead when the launcher opens. This helps most when Minecraft is on a hard disk
- Crowded servers: one switch on the profile page makes the video settings light for places with many players. Switching it off brings your settings back
- After a crash the launcher changes what caused it, when it knows the cause: more memory, less memory, careful Java settings, or a check of all game files
- A game that only took too long to close is no longer reported as a crash
- Minecraft 26.1 and newer uses ZGC, the memory manager Mojang chose for it, so there are fewer short freezes
- Renderer switch at the top of every profile page: Sodium with OpenGL, or Vulkan. Minecraft 26.2 and newer keeps Sodium on Vulkan, older versions use VulkanMod instead
- Download buttons show Downloading and the progress
- Files that were checked recently are not checked again at every start of Minecraft. A crash or a repair checks everything
- The launcher window needs less of the graphics card

# QZI Launcher 1.0.0

First public version.

- Separate profiles for Vanilla, Fabric, Quilt, Forge and NeoForge, with mods and modpacks from Modrinth and CurseForge
- QZI Import finds profiles of Modrinth App, Prism Launcher, MultiMC, CurseForge App, Minecraft Launcher, ATLauncher, GDLauncher, FTB App and Lunar Client, and copies what you choose
- Renderer choice for every profile in QZI Boost, with a backup before each change
- Performance page with live graphs
- The installer asks for two folders: one for QZI Launcher and one for Minecraft (profiles, worlds, mods and game files)
- New versions are found on GitHub. The launcher tells you at start, and Update installs the new version and opens it again. Profiles, worlds, mods and settings stay as they are
- Your Discord status shows the server you play on, singleplayer, the main menu or that you are in the launcher. It can be switched off in Settings > Integrations. Servers reached by an IP address are shown only as a private server
