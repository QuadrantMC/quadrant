<!-- @format -->

<p align="center">
  <img src="public/logoNoBg.svg" alt="Quadrant logo" width="128" height="128"/>
</p>

<h1 align="center">Quadrant for Minecraft</h1>

<p align="center">
  <b>A modpack for everything you play, one click from the game.</b>
  <br/>
  Plays Minecraft itself, and works with the Minecraft Launcher and Prism Launcher. Open source, no ads, built natively in Rust.
</p>

<p align="center">
  <b>NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.</b>
  <br/>
  Made by Demir Yerli (MrQuantumOFF). Contact: <a href="mailto:help@usequadrant.dev">help@usequadrant.dev</a>
</p>

<p align="center">
  <a href="https://usequadrant.dev">Website</a> ·
  <a href="https://github.com/QuadrantMC/quadrant/releases/latest">Latest release</a> ·
  <a href="docs/cli.md">CLI docs</a> ·
  <a href="https://translate.usequadrant.dev">Translate</a> ·
  <a href="https://github.com/QuadrantMC/quadrant/issues">Report a bug</a> ·
  <a href="https://status.bultek.com.ua/status/main">Service status</a>
</p>

<p align="center">
  <img src="Screenshots/1.png" alt="Quadrant's Play page, a list of modpacks that each have a Play button" width="800"/>
</p>

## Why Quadrant

- **Press Play.** Start Minecraft with any modpack. Each game has its own worlds, settings and Java. Or apply a modpack to the Minecraft Launcher or Prism Launcher in one click.
- **Modrinth and CurseForge together.** Search both at once for mods, resource packs and shaders. Dependencies come along.
- **Change without fear.** Update everything at once, turn mods off, move to another Minecraft version, and go back if something breaks.
- **Crashes explained.** Quadrant says why a game crashed where it can, and repairs it or finds the mod that breaks it.
- **Play with friends.** Let them into your world with the same mods, without a rented server. You connect directly, once both of you agree to see each other's IP addresses.
- **Share with a code.** Send friends a code with Quadrant Share.
- **Back up and collaborate.** Quadrant Sync keeps modpacks and settings across your computers, and lets you edit packs together.
- **Terminal friendly.** Everything above is also in the <code>quadrantmc</code> command (<a href="docs/cli.md">docs</a>).

Managing mods needs no account. Playing from Quadrant, friends, sharing and Sync use a free Quadrant ID.

Available in English, Turkish and Ukrainian. [Help translate it](https://translate.usequadrant.dev).

## Installation

<table align="center">
  <tr>
    <td valign="middle"><a href="https://flathub.org/apps/details/dev.mrquantumoff.mcmodpackmanager"><picture><source media="(prefers-color-scheme: dark)" srcset="https://flathub.org/api/badge?svg"/><img height="60" alt="Download on Flathub" src="https://flathub.org/api/badge?svg&amp;light"/></picture></a></td>
    <td valign="middle"><a href="https://apps.microsoft.com/detail/9nlt70m0tvd0"><picture><source media="(prefers-color-scheme: dark)" srcset="https://get.microsoft.com/images/en-us%20dark.svg"/><img height="60" alt="Download on Microsoft Store" src="https://get.microsoft.com/images/en-us%20light.svg"/></picture></a></td>
    <td valign="middle"><a href="https://aur.archlinux.org/packages/quadrant-bin"><img height="46" alt="Get it on AUR" src="https://img.shields.io/aur/version/quadrant-bin?style=for-the-badge&logo=archlinux&label=Get%20it%20on%20AUR"/></a></td>
  </tr>
</table>

You can also [download a build manually](https://github.com/QuadrantMC/quadrant/releases/latest) for Linux and Windows (x86_64/aarch64) or macOS (Apple Silicon).

> [!NOTE]
>
> On macOS, approve the app in **Privacy & Security** before the first launch, and choose **Always allow** when it asks to use the keychain. Quadrant ID and Sync need keychain access.

## Screenshots

<table>
  <tr>
    <td><img src="Screenshots/5.png" alt="See and change everything in a modpack"/></td>
    <td><img src="Screenshots/2.png" alt="Search Modrinth and CurseForge together"/></td>
  </tr>
  <tr>
    <td align="center">See and change everything in a modpack</td>
    <td align="center">Search Modrinth and CurseForge together</td>
  </tr>
  <tr>
    <td><img src="Screenshots/4.png" alt="Look closely before you install"/></td>
    <td><img src="Screenshots/6.png" alt="Join a friend's world with the same mods"/></td>
  </tr>
  <tr>
    <td align="center">Look closely before you install</td>
    <td align="center">Join a friend's world with the same mods</td>
  </tr>
</table>

## Troubleshooting

- **A modpack fails to apply right after installing Quadrant**: delete your `mods` folder and try again.
- **Quadrant ID, Share or Sync don't work**: make sure your system clock is synced, then check the [status page](https://status.bultek.com.ua/status/main).
- **Something doesn't work on Windows**: try enabling developer mode in system settings, or reinstall the app from the Microsoft Store.
- **Requesting deletion of your data**: update to the latest version first. See the [privacy policy](https://usequadrant.dev/privacy) for what the app collects.

## Development

See [DEVELOP.md](DEVELOP.md) to set up, build and package the app, and [TESTING.md](TESTING.md) for running the tests. The backend lives in a Rust crate of its own, documented in [docs/quadrant-core.md](docs/quadrant-core.md).

## License

Quadrant is licensed under the [Mozilla Public License 2.0](LICENSE). Using Quadrant ID is subject to the [Quadrant ID terms of service](https://usequadrant.dev/terms).
