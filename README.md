<!-- @format -->

<p align="center">
  <img src="public/logoNoBg.svg" alt="Quadrant logo" width="128" height="128"/>
</p>

<h1 align="center">Quadrant for Minecraft</h1>

<p align="center">
  <b>Keep a modpack for every server and switch between them in one click.</b>
  <br/>
  Works with the Minecraft Launcher and Prism Launcher. Open source, no ads, built natively in Rust.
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
  <a href="https://crowdin.com/project/quadrant-for-minecraft">Translate</a> ·
  <a href="https://github.com/QuadrantMC/quadrant/issues">Report a bug</a> ·
  <a href="https://status.bultek.com.ua/status/main">Service status</a>
</p>

<p align="center">
  <img src="Screenshots/1.png" alt="Quadrant's modpack list, with modpacks synced and ready to apply" width="800"/>
</p>

## Why Quadrant

- **Switch in one click.** Apply a modpack and your game has it. Clear it to get your own mods back.
- **Modrinth and CurseForge together.** Search both at once for mods, resource packs and shaders. Dependencies come along.
- **Update everything.** Update the mods in a modpack from either site.
- **Share with a code.** Send friends a code with Quadrant Share.
- **Back up and collaborate.** Quadrant Sync keeps modpacks and settings across your computers, and lets you edit packs together.
- **Terminal friendly.** Everything above is also in the <code>quadrantmc</code> command (<a href="docs/cli.md">docs</a>).

Managing mods needs no account. Sharing and Sync use a free Quadrant ID.

Available in English, Turkish and Ukrainian. [Help translate it](https://crowdin.com/project/quadrant-for-minecraft).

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
    <td><img src="Screenshots/2.png" alt="Searching for shaders on Modrinth and CurseForge"/></td>
    <td><img src="Screenshots/4.png" alt="Installing a mod into a modpack"/></td>
  </tr>
  <tr>
    <td align="center">Search Modrinth and CurseForge</td>
    <td align="center">Install mods with their dependencies</td>
  </tr>
  <tr>
    <td><img src="Screenshots/3.png" alt="Managing installed resource packs and shaders"/></td>
    <td><img src="Screenshots/1.png" alt="Modpacks synced with Quadrant Sync"/></td>
  </tr>
  <tr>
    <td align="center">Manage installed resource packs and shaders</td>
    <td align="center">Apply, share and sync modpacks</td>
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
