<!-- @format -->

# Privacy Policy

**Effective date:** 31 December 2026

Earlier versions of this policy are available in the [commit history](https://github.com/QuadrantMC/quadrant/commits/next/PRIVACY_POLICY.md).

This policy explains what information Quadrant collects, why, how long it is kept, who it is shared with, and the choices you have. It covers:

- the **Quadrant** desktop app and **Quadrant-Native**, together with the `quadrantmc` command-line tool (the "app");
- **Quadrant ID** accounts and the account pages at [mrquantumoff.dev/account](https://mrquantumoff.dev/account);
- the Quadrant API at `api.usequadrant.dev`, including Quadrant Share, Quadrant Sync, settings sync, synced skins and mod uploads;
- the website [usequadrant.dev](https://usequadrant.dev).

Quadrant is developed and operated by MrQuantumOFF ("we", "us"). For any privacy question or request, email [help@usequadrant.dev](mailto:help@usequadrant.dev).

**We do not sell your personal information, and we do not use it for advertising.**

## 1. Summary

- The app works without an account. Mods, modpacks and settings are stored on your computer.
- Basic **usage statistics** are on by default. You can turn them off in Settings at any time, and turning them off deletes them from our servers.
- A **Quadrant ID** account is optional. It stores your email address, username, display name and a hashed password, any GitHub, Discord or Microsoft account you connect, plus whatever you choose to sync or share.
- Accounts with upload access can **upload mod files**. Uploaded files are public to anyone who has their link.
- You can choose to sign in to Quadrant ID with **GitHub**, **Discord** or **Microsoft**. We then store which GitHub, Discord or Microsoft account is connected to your Quadrant ID (its ID and username, which for Microsoft is the account's email address). If you create your account with GitHub or Discord, you can also use the email address the provider has verified as your account's email address.
- If the app offers it to you, you can connect your **Minecraft account** to your Quadrant ID. We then store a sign-in to it, encrypted, so that your other computers don't have to ask Microsoft again. You can add a password that protects your saved Minecraft sign-in.
- You can download all of your account data, or permanently delete your account, from the account page.

## 2. Usage statistics

### What is sent

When **Collect data** is turned on, the app sends the following to the Quadrant API:

- the app version;
- your operating system (Windows, macOS or Linux);
- the number of items downloaded from Modrinth and from CurseForge;
- an **installation ID**;
- a timestamp.

The installation ID is a random identifier (a UUID) created the first time the app runs. It is **not** derived from your hardware and is never synced to your other devices. Its purpose is to keep one record per installation instead of a new record on every launch. Usage statistics are not linked to your Quadrant ID account, but shares you create while signed in record the installation they came from (see section 3).

The server records the country your request came from, as reported by our network provider (Cloudflare). Your IP address is used for this lookup but is **not stored**. If no country is available, the server records "unknown".

### When it is sent

The app sends this data each time it starts, after you share a modpack with Quadrant Share, and when you turn the setting on. Nothing is sent while the setting is off.

### What is public

The usage figures are published at [usequadrant.dev/usage](https://usequadrant.dev/usage). The public view lists each installation's version, operating system, download counts and country, without installation IDs.

The record for a single installation can be viewed at `usequadrant.dev/usage/<installation ID>` by anyone who knows that ID. The app links to your own record in Settings. Treat your installation ID like a private link, and don't share it.

### Your choices

- Usage statistics are **on by default**. You can turn them off at any time in **Settings → Collect data**, or with `quadrantmc settings set collectUserData false`.
- Turning the setting off, or choosing **Delete your usage data**, deletes your installation's usage record and any anonymous Quadrant Share link it created.
- If you turn the setting off on another device and the change reaches this device through settings sync, your server record is not deleted. Use **Delete your usage data** on the device itself.
- Builds compiled without the default features (for example, some community packages) contain no usage reporting at all.

### Retention

Each installation has one record, which is overwritten every time new data is sent. The record is kept until you delete it as described above.

## 3. Quadrant Share

Quadrant Share creates a short code that other people can use to import your modpack.

- **What is stored:** the modpack manifest (its name, Minecraft version, mod loader and the list of mods with their download links, including links to uploaded mod files), the share code, and how many times the code can still be used.
- **Who can see it:** anyone who has the code. They can view the modpack on usequadrant.dev or import it in the app.
- **What it requires:** Quadrant Share requires usage statistics to be on, because each share is tied to your installation ID. When you are signed in, the share is tied to both your account and your installation ID.
- **Retention:** a share is deleted once all of its uses are spent, when you create a new share (which replaces the old one), or when you delete your usage data (for anonymous shares) or your account (for account shares).

## 4. Quadrant ID

### Account information

To create an account, we collect:

- **an email address:** to verify that you control it (or, if you sign up with GitHub or Discord, to rely on their verification), to reset your password, and to send security notices such as new sign-ins or email address changes;
- **a username:** public to other Quadrant users. Other people use it to invite you to a Quadrant Sync modpack;
- **a display name:** shown in your account and to the people you sync modpacks with;
- **a password:** stored only as an Argon2id hash. We never store or see your password in readable form.

### Signing in with GitHub, Discord or Microsoft

You can create a Quadrant ID, or sign in to one, with a GitHub, Discord or Microsoft account. This is optional: every Quadrant ID still has its own password and email address, and you can connect or disconnect a provider at any time in the **Connected accounts** section of your account page.

When you choose a provider, your browser is sent to GitHub, Discord or Microsoft, which asks you to approve the request (GitHub and Microsoft may only ask the first time) and then tells us who you are.

- **What we ask the provider for:** your profile and your email addresses on GitHub (the `read:user` and `user:email` permissions), your account identity and email address on Discord (the `identify` and `email` permissions), or your basic profile and email address on Microsoft (the `openid`, `profile` and `email` permissions). We ask for nothing else, and we cannot act on your behalf, post, or read your repositories, servers, messages, mail or files.
- **What we read:** your account ID at the provider, your username, your display name, and your email address together with whether the provider has verified it. On GitHub we use only your primary email address, and only if it is verified. Microsoft does not tell us whether your address is verified, so we use it only as your username there, or your display name if there is no address. To create a Quadrant ID with Microsoft, you confirm an email address with a code we send you.
- **What we store:** the provider's name, your account ID at that provider, your username there, and the date you connected it. We keep this to recognise you the next time you sign in that way.
- **What we do not store:** the access token the provider gives us. It is used only to read the details above, straight after you approve, and is then discarded. The provider's answer contains more than we use (for example a link to your profile picture and, on GitHub, all of your email addresses). We do not keep or use any of it.
- **Your email address:** if the provider reports your email address as verified, you can use it for your new Quadrant ID without receiving a verification code from us. It then becomes your account's email address, as described under "Account information". You can choose a different address instead, which we verify by emailing you a code. The email address of a provider you connect to an existing Quadrant ID is not stored.
- **Your display name at the provider** is only used to suggest a display name when you create your account. **Your username at the provider** is used to suggest a username, and is stored as it was when you connected, so we can show you which account is connected. You can change both suggestions before the account is created.

If your provider account's verified email address already belongs to a Quadrant ID that has not connected that provider, we do not sign you in. Sign in with your password and connect the provider from your account page instead.

Because your browser is sent to the provider, GitHub, Discord or Microsoft receives your IP address and browser details directly, as on any visit to it, and learns that you signed in to Quadrant ID and when. We do not send them any of your Quadrant data. Their handling of your data is covered by the [GitHub Privacy Statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement), the [Discord Privacy Policy](https://discord.com/privacy) and the [Microsoft Privacy Statement](https://www.microsoft.com/privacy/privacystatement). Disconnecting a provider deletes our record of the connection. To also withdraw the permission you gave, remove Quadrant ID from the authorized apps in your GitHub, Discord or Microsoft settings.

### Connecting a Minecraft account

We turn this on for one group of accounts after another, so the app may not offer it to you yet. Where it does, there is a "Minecraft accounts" card on its Account page. Until then the app never asks for access to a Minecraft account and contacts none of the services named here. Connections you made while it was offered stay until you disconnect them, which your account page can do as well.

Where it is offered, you can connect the Microsoft accounts you play Minecraft with to your Quadrant ID from the app, up to ten. What follows applies to each of them. This is optional and separate from signing in to Quadrant ID with Microsoft: neither does the other. Once one is connected, every computer signed in to your Quadrant ID can start a Minecraft session with it without another Microsoft sign-in.

- **What we ask Microsoft for:** permission to sign in to Xbox Live as you and to keep that permission while you are away (the `XboxLive.signin` and `offline_access` permissions). Minecraft accounts use Xbox Live to sign in. We don't get your Microsoft password, and this permission doesn't cover your mail or files.
- **What we store:** a saved sign-in (a Microsoft refresh token), encrypted; whether it has a password; your Minecraft name and ID (UUID), so we can show which account is connected; whether it is the one to play with by default; whether Microsoft still accepts the sign-in; and when it was connected and last changed.
- **What Quadrant can do with it:** without a password, our server can decrypt the saved sign-in and use it to renew it with Microsoft. It does so when one of your computers asks for a Minecraft session, and gives that computer a short-lived Microsoft access token. The encryption key is kept apart from the database, so a copy of the database alone is of no use to anyone. But we, or someone who took over our server, could use the saved sign-in.
- **The optional Minecraft password:** it protects your saved Minecraft sign-in. The app encrypts the sign-in on your computer before we store it, and the password never leaves your computer. We can't read what we store then. There are limits:
  - Our server still handles the readable sign-in in memory when you connect the account and each time a computer renews it, because Microsoft only accepts it together with our app's secret. It doesn't store or log it. So this is not end-to-end encryption.
  - A short or common password can be guessed by someone who has both our database and our encryption key.
  - We can't recover a forgotten password. Connect the Minecraft account again instead.
- **On your computer:** the Minecraft session is kept in memory only. With a password, the key that opens the saved sign-in is stored in your operating system's secure credential store, unless you choose to be asked every time. The password itself is never stored. The key is deleted when your sign-in to Quadrant ID ends or you disconnect the account.
- **Who else is involved:** your browser signs in at Microsoft, which receives your IP address and browser details directly. The app then contacts Xbox Live and Minecraft's services (Mojang) from your own computer, as described in section 9. Our server contacts only Microsoft, to exchange and renew the sign-in, and sends it nothing else about you.
- **Skins and capes:** the app can show what your player wears and, when you ask it to, change that at Minecraft: put on a skin or a cape, or take one off. This happens between your computer and Minecraft's services only. We don't receive or store your skins, except those you choose to sync (see "Synced skins" in section 5). Everybody who sees your player in Minecraft sees the change, as with any skin.
- **Disconnecting:** you can disconnect the account in the app or on your account page at any time, which deletes the saved sign-in from our database. To also withdraw the permission at Microsoft, remove Quadrant from the apps with access to your Microsoft account.

We send you a security notice when a Minecraft account is connected and when its Minecraft password is turned off.

### Security features

- **Passkeys:** we store your passkey's public key, the label you give it, and when it was created and last used. Your private key never leaves your device. We do not collect information about your device or authenticator.
- **Two-factor authentication (TOTP):** we store the secret your authenticator app uses to generate codes. If it is turned on, it is also required when you sign in with GitHub, Discord or Microsoft.
- **Verification codes:** codes we email you (for registration, password resets and email changes) expire after 5 to 15 minutes.

### Sign-ins

When you sign in, we determine the country of the sign-in so we can include it in security notices.

- On mrquantumoff.dev, the country comes from our hosting provider (Vercel).
- In other cases, it comes from our network provider (Cloudflare). If neither is available, your IP address is sent to [ipinfo.io](https://ipinfo.io) to look up the country.

Your IP address is never written to our database. It is held in server memory for rate limiting (up to one hour), and the country looked up for it is cached in memory for up to 30 days. Your session token contains your IP address, your country and a device name. It expires 6 hours after it was issued, or 30 days if you chose "Remember me". While you use the account pages, they replace it with a new one that carries the same details, so you stay signed in until you sign out or stop using them for that long.

If email notifications are turned off, security notices (the sign-in method and country) are saved as notifications in your account instead of being emailed.

### Cookies and local storage

The account pages keep your session token in your browser's local storage. The API may also set one strictly necessary cookie, `quadrant_id_token`, to keep you signed in. We do not use advertising or tracking cookies.

When you start signing in with GitHub, Discord or Microsoft, the account pages set one more strictly necessary cookie, `qid_social_state`. It holds a random value that lets us check that the answer from the provider belongs to the sign-in your browser started. It expires after 10 minutes and is removed as soon as you come back from the provider. If you cancel at the provider or do not come back, it expires by itself. It is not set when you connect a provider from your account page.

For the same round trip, and also when you connect a provider from your account page, the page keeps the provider you chose, whether you are signing in or connecting, the page to return to and your "remember me" choice in your browser's session storage. It is removed when you return from the provider, or, if you still have to enter a two-factor code or finish creating your account, once you are signed in. If you do not finish, it is cleared when you close the tab.

In the app, your sign-in tokens are stored in your operating system's secure credential store (Windows Credential Manager, macOS Keychain or the Linux Secret Service). They are removed and revoked when you sign out. The key for a Minecraft password, if you use one, is stored there too (see "Connecting a Minecraft account").

## 5. Quadrant Sync, settings sync, synced skins and mod uploads

These features require a Quadrant ID.

- **Quadrant Sync** stores each synced modpack's name, Minecraft version, mod loader, mod list and the time it was last synced.
  - Every member of a modpack can see its contents and the usernames of the other members.
  - When someone changes the modpack, invites a member or removes one, the other members are notified with that person's display name.
- **Settings sync** is on by default when you are signed in. It stores a selected set of app preferences: data collection, enabled mod sources, news feeds, theme, interface scale, cache duration and similar options.
  - Only you can read it.
  - It never includes your installation ID, file paths or Minecraft folder location.
  - You can turn it off in Settings.

### Synced skins

You can keep some of your Minecraft skins with your Quadrant ID, so that they are on all your computers and on your account page. We never upload a skin by ourselves: you pick each one in the app, or add it on your account page.

- **What is stored:** the skin's picture, a fingerprint of it (a SHA-512 hash of its pixels), its name, whether its arms are slim, and when you added it and last changed it. We draw the picture anew from its pixels, so nothing else that was in your file is kept. We don't store which Minecraft account wears it.
- **Who can see it:** only you, in the app, on your account page at mrquantumoff.dev, and in other apps you give access to your synced data. The pictures aren't encrypted in a way that keeps us from reading them: we, or someone who took over our server, could look at them. Our administrator tools don't show them.
- **On your computers:** when you open the skins in the app, it gets the synced ones and keeps them as described in section 10.
- **How long:** until you stop syncing a skin, delete it in the app or on your account page, or delete your account. If you delete a synced skin in the app while it can't reach our server, it is deleted from our database the next time the app syncs your skins, or as you sign out. If the app can't reach our server then either, or your sign-in ends in another way before that, the skin stays with your Quadrant ID, and the app gets it again after your next sign-in. You can then delete it again in the app or on your account page. Your computers keep their copies until you delete them there.

### Mod uploads

Some accounts can upload mod files (`.jar`) that aren't available on Modrinth or CurseForge, so that shared and synced modpacks can include them. Nothing is uploaded unless you choose to upload it.

- **What is stored:** the file, its size and its SHA-512 hash, the file name, the date you uploaded it, and which account uploaded it. If several accounts upload the same file, we store the file once and keep a separate record for each account.
- **Who can see it:** anyone who has the download link can download the file, without an account. The link contains the file's name and hash, and is included in the modpacks you share or sync. We don't show people who download a file which account uploaded it. Don't upload a file that contains personal information.
- **Checking for existing copies:** before an upload, the app checks whether the file is on Modrinth or CurseForge, as described in section 9. Our server then checks the same when you upload it, by sending the file's hash to Modrinth and its CurseForge fingerprint to CurseForge. It sends them nothing else: not the file, its name, your account or your IP address. A file that is published there is refused and not kept. When the file doesn't fit your account's limits, the app sends its hash to the Quadrant API to find out whether someone else has uploaded the same file. A signed-in user who has a file can learn this way that it was uploaded, but not by whom.
- **Downloading:** files are served from our file storage at `s3.usequadrant.dev`, through Cloudflare. They receive the IP address of whoever downloads a file, as with any download.
- **What we check:** our server checks that a file is a valid `.jar` and matches its hash. We don't scan files for malware or review them before they become available. Administrators may examine a file after a report.
- **Deleting:** you can delete your uploads at any time from your account page or the app. The file itself is deleted once no account has it uploaded. Copies that other people already downloaded are not affected.
- **Banned files:** when an administrator bans a file, we delete it, notify the accounts that uploaded it, and keep its hash, its file name, the reason and the date, so that it can't be uploaded again. This record doesn't say who uploaded the file.

### Reports

The Report button on a shared modpack opens a draft in your own email app, addressed to [report@usequadrant.dev](mailto:report@usequadrant.dev). The draft names the modpack, its share code or Quadrant Sync ID, and links to the uploaded files in it. Nothing is sent until you send the email. We use your email address and what you write only to handle the report. We don't tell the person you report who you are, unless the law requires it.

## 6. Signing in to other apps with Quadrant ID

Other applications can let you sign in with Quadrant ID. Before an app gets access, you are shown which permissions it is asking for. Depending on what you approve, the app may receive:

- your account ID;
- your display name and username;
- your email address;
- your Quadrant Sync modpacks, synced skins, shares, uploaded mods, synced settings and notifications. An app that may read or change your synced modpacks may do the same with your synced skins. An app that may change your synced modpacks or shares may also upload and delete mod files on your behalf.

Resetting your password revokes access for every app at once. To revoke a single app, sign out of it if it offers that option, or ask us to revoke it. Approved access tokens expire after one hour. Refresh tokens expire after 30 days and are then deleted. Once an app has received your data, its use of that data is governed by that app's own privacy policy.

## 7. Your rights and choices

From your account page you can:

- **view and edit** your username, display name, email address and notification preferences;
- **connect or disconnect** a GitHub, Discord or Microsoft account;
- **disconnect** your Minecraft account, if you connected one;
- **download your data:** a copy of your account, synced modpacks, synced skins with their pictures, synced settings, notifications, passkeys (without key material), connected GitHub, Discord and Microsoft accounts (provider, username and date, without the provider's account ID), your connected Minecraft account (name, ID, date and whether it has a password, without the saved sign-in), app grants, shares, and the list of mods you uploaded;
- **delete your account:** this permanently deletes your account and everything linked to it, including passkeys, connected GitHub, Discord and Microsoft accounts, your connected Minecraft account and its saved sign-in, two-factor settings, notifications, app grants, synced settings, synced skins, account shares, your mod uploads, your Quadrant Sync memberships, and synced modpacks that would be left without an administrator. If you have an active subscription, cancel it before deleting your account.

Usage statistics are tied to an installation, not to an account. Deleting your account does not delete them; turn them off in the app as described in section 2. Notifications that other members already received about your activity in a shared modpack remain in their accounts. A mod file you uploaded stays available if another account uploaded the same file.

Depending on where you live, you may have additional rights, such as the right to object to or restrict processing, or to lodge a complaint with your local data protection authority. To exercise any right that the account page doesn't cover, email [help@usequadrant.dev](mailto:help@usequadrant.dev).

## 8. Who we share data with

We share data only as described in this policy:

- **Email delivery:** our email provider receives your email address and the content of the messages we send you.
- **Cloudflare:** our API and file storage are served through Cloudflare, which processes requests to them (including your IP address) to deliver and protect the service. usequadrant.dev is served through Cloudflare too, and uses Cloudflare Web Analytics, as described in section 11.
- **ipinfo.io:** may receive the IP address of a sign-in to look up its country, as described in section 4.
- **GitHub, Discord and Microsoft:** only if you choose to sign in with or connect one of them. Your browser is sent to the provider, so the provider receives your IP address and browser details directly, as on any visit to it. Our server then exchanges a one-time code with the provider to read the details listed in section 4. That request comes from our server and contains our app's ID and secret, the code and our return address. The provider learns that you signed in to Quadrant ID and when; we send it none of your Quadrant data.
- **Microsoft, for Minecraft:** only if you connect a Minecraft account. Our server sends Microsoft the one-time code or the saved sign-in together with our app's ID and secret, and nothing else about you. Microsoft learns when you connect the account and when a sign-in is renewed.
- **Vercel:** hosts mrquantumoff.dev and runs Vercel Web Analytics and Speed Insights on it. These collect aggregated page-view and performance data without cookies.
- **Apps you authorize:** receive only the information you approve (see section 6).
- **Other Quadrant users:** can see your username, the display name used in shared modpacks, and the content of modpacks you sync with them or share codes for. Anyone with the link can download the mod files you upload.
- **Quadrant administrators:** can view and manage account details (email address, username, display name, whether two-factor authentication is on, your passkeys' labels and dates, group membership, and the mod files you uploaded) to provide support and enforce the [Terms of Service](https://usequadrant.dev/terms). The administrator tools do not show your connected GitHub, Discord, Microsoft or Minecraft accounts, your synced skins, or the contents of your synced modpacks or settings.
- **Legal requirements:** we may disclose information if the law requires it.

## 9. Third-party services the app connects to

To do its job, the app connects directly to services we do not operate. Each one receives your IP address and the requests needed for the feature you are using, under its own privacy policy:

- **Modrinth** (`modrinth.com`): searching, browsing and downloading mods, and identifying the files of mods, resource packs, shaders and data packs you already have. To identify files, the app sends their hashes, not the files themselves.
- **CurseForge** (`curseforge.com`, `forgecdn.net`): the same, using file fingerprints.
- **Where a modpack has its files:** a modpack that you install can name files on GitHub (`github.com`, `raw.githubusercontent.com`) and GitLab (`gitlab.com`). One that was exported from Quadrant can name other websites too, which the app shows you before it downloads anything from them. The app downloads the files straight from there, so these sites receive your IP address and which files you ask for.
- **Prism Launcher metadata** (`meta.prismlauncher.org`): Minecraft and mod loader version information.
- **GitHub:** downloading app updates. The app asks the Quadrant API whether an update is available, sending your current version, channel, platform and architecture, and then downloads the installer.
- **Xbox Live and Minecraft's services** (`xboxlive.com`, `minecraftservices.com`, run by Microsoft and Mojang): only if you connected a Minecraft account, and only while the app offers it to you. To start a Minecraft session, the app sends Xbox Live a short-lived Microsoft access token, and Minecraft's services the Xbox Live token it gets for that. It then reads your Minecraft name and ID, and what your player wears. If you change your skin or cape, it sends Minecraft's services the picture of the skin and whether its arms are slim, or which of your capes to show. The app draws the picture anew first, so nothing else that was in your file is sent. They learn your IP address and that you signed in through Quadrant. The [Microsoft Privacy Statement](https://www.microsoft.com/privacy/privacystatement) covers them.
- **Minecraft's pictures** (`textures.minecraft.net`, run by Mojang): only together with the above, to get the pictures of the skin and the capes that your player has.
- **Where Minecraft and mod loaders come from:** only if the app has a Play page, from which it can start Minecraft itself. We turn that on for one group of accounts after another, and later for everybody. Starting Minecraft needs a Quadrant ID. The app downloads the game and what it runs with straight from those who publish it, and asks them which versions there are when you open the Play page's version lists or start a game. They receive your IP address, which files you ask for, and that Quadrant asks for them. The app sends them nothing about you, your accounts or your mods.
  - **Mojang:** `piston-meta.mojang.com`, `piston-data.mojang.com`, `launchermeta.mojang.com`, `launcher.mojang.com`, `libraries.minecraft.net` and `resources.download.minecraft.net`, for the game, its libraries, its sounds and languages, and Java.
  - **Eclipse Adoptium:** `api.adoptium.net` and its releases on GitHub, for Java.
  - **Azul:** `api.azul.com` and `cdn.azul.com`, for Java, if you choose Azul Zulu or neither Adoptium nor Mojang has one for your computer.
  - **IBM Semeru:** `api.adoptopenjdk.net` and its releases on GitHub, for Java, only if you choose it.
  - **Maven Central:** `repo1.maven.org`, for libraries that Mojang doesn't have for computers with an ARM processor.
  - **The mod loader you choose.** The list of loaders asks all of these which versions they have:
    - Fabric: `meta.fabricmc.net`, `maven.fabricmc.net`
    - Quilt: `meta.quiltmc.org`, `maven.quiltmc.org`
    - Forge: `files.minecraftforge.net`, `maven.minecraftforge.net`
    - NeoForge: `maven.neoforged.net`
    - Legacy Fabric: `meta.legacyfabric.net`, `maven.legacyfabric.net`, `repo.legacyfabric.net`
    - Ornithe: `meta.ornithemc.net`, `maven.ornithemc.net`
    - Babric: `meta.babric.glass-launcher.net`, `maven.glass-launcher.net`
  - **Mesa for Windows** (`github.com/pal1000/mesa-dist-win`): only if you turn on Zink on Windows.
- **Minecraft servers in a game's list:** only if the app has a Play page, and only when you look at the list there. The app asks each server how many people play on it, as Minecraft's own list does. The server receives your IP address.
- **mclo.gs** (`api.mclo.gs`): only when you share a log of a game and confirm it. The app sends the log, with the crash report if you want that, the versions of Minecraft and the mod loader, and Quadrant's version. Before that it takes out, on your computer, your sign-in, the names and IDs of your Minecraft accounts, your computer's user name in folder names, IP addresses, the addresses of servers, and e-mail addresses. You can read exactly what will be sent first. Chat messages, other players' names and the names of your worlds and mods can be in a log and are not taken out. Anyone with the link can read it. The site deletes a log 90 days after it was last read, and you can delete it sooner from the app.
- **Minecraft itself**, once it runs, connects to Mojang's services and to the servers you play on, as it does from any launcher. Mods can connect to more.
- **blog.mrquantumoff.dev:** the in-app news feed.

The app does not use crash reporting, advertising or any other analytics services. It connects to a Microsoft or Minecraft account only if it offers that to you and you connect one yourself.

## 10. Data stored on your device

The app stores its settings, your installation ID and a download cache in its data folder on your computer. Cached files are removed after 30 days by default; you can change this in Settings.

The app also creates and changes files in your Minecraft folder, which is how it installs mods, modpacks, resource packs and shaders. When you apply a modpack, the app replaces your `mods` folder with a link to that modpack, and backs up an existing `mods` folder first. The app prints its own logs to the console only. They are never saved to a file or uploaded.

A modpack, an installed pack, an instance, a world, a data pack or a screenshot that you delete goes into a hidden folder on the same drive, so that you can put it back for 30 days. After that it is deleted for good, or sooner when the drive is nearly full or you say so.

If you set a proxy in Settings, the app keeps its address and your name for it in its settings, and the password in your operating system's secure credential store. None of them is uploaded, not even with settings sync. The proxy gets the name and the password when the app connects through it.

While you are signed in, the app also keeps which features are turned on for your account. Signing out deletes that. While nobody is signed in, it asks our API about once an hour which features are turned on for everybody, and keeps the answer. The request says nothing about you or your installation. As with any request, our server receives your IP address and the app's version.

If you connected Minecraft accounts, the app keeps this on your computer as well. We don't receive any of it, except the skins you choose to sync.

- The ID numbers that our server gave the connections, in the app's settings. They name nobody, and go when you sign out of Quadrant ID or disconnect the accounts.
- Your skins, as pictures in the folder `skins` in the data folder: the ones you added, the ones you synced on another computer or your account page, and what your players wore when the app looked. They stay until you delete them. A file next to them says how wide each skin's arms are and which cape it was worn with, and, until you sign out of Quadrant ID, which skin each player was last seen in, with a fingerprint of its picture, and which skins are synced: your account ID, and each skin's fingerprint, name and arms as they were at the last sync. A synced skin that you deleted while it couldn't be synced is noted there by its fingerprint until it is deleted from our database too. If Minecraft asked for a pause between changes, the file also keeps the player's ID for the few minutes of the pause. The ID goes when the app next starts or changes the file after that.

If you use the app's Play page, it keeps the following on your computer too. None of it is uploaded, except for a log that you share yourself (section 9).

- A game folder and options for each modpack or Minecraft that you play there, in the data folder. Your worlds are in there. A modpack's worlds stay when you delete only the modpack. Next to them are the game's files, mod loaders and Java, which all of them share.
- What the game printed the last two times you played each of them, up to 8 MB each, as files next to its game folder. The app takes the access token of your Minecraft session out first. The game writes your player name there, and possibly chat messages and server addresses. The files go when they are replaced or you delete the worlds. The game keeps logs and crash reports of its own in its folder. If Java itself crashes, the app takes the access token out of Java's report before showing it to you.
- The recordings you make to find out what is slow in a game, as Java Flight Recorder files next to its game folder. They can contain your computer's user name and the names of folders on it. The access token of your Minecraft session, your environment variables and the list of other programs that run are left out. They stay until you delete them or the worlds.
- For each log you shared on mclo.gs: its link, the name of what you played, when you shared it, and the code that can delete it from the site. They go when you delete the log from the site in the app.
- The name and ID (UUID) of each Minecraft account you played with or checked on this computer, and when that was, in your operating system's secure credential store, so that you can play offline. They are deleted when your sign-in to Quadrant ID ends or you disconnect the Minecraft account. While a game runs, the name is also in a file next to its game folder.

## 11. Websites

- **usequadrant.dev** counts its visits with Cloudflare Web Analytics. We set no cookies there and use no advertising. Fonts are served from our own server.
  - Cloudflare adds a small script to the pages. It reports the address of the page you visit, the page that linked you there, how fast the page loaded, and your browser and operating system. Cloudflare also sees your IP address, as on every request to the site, and shows us the country. We only see totals.
  - The script stores nothing on your device: no cookies and no local storage.
  - It does not run on `usequadrant.dev/usage/<installation ID>` or on the checkout page. On a page for a shared modpack, the address it reports contains the share code.
  - You can block `static.cloudflareinsights.com` in your browser. The site works the same without it.
  - To offer the right installer, the download button checks your browser's reported operating system and architecture on your device.
  - Modpack pages load mod information and images from Modrinth and CurseForge.
- **mrquantumoff.dev** uses Vercel Web Analytics and Speed Insights, as described in section 8.

## 12. Server logs and security

The Quadrant API logs each request's method, path, response status and duration, for operating and debugging the service. **It does not log IP addresses or query strings.** IP addresses are held in memory for up to an hour to limit abuse, for example to cap repeated sign-in attempts. Our hosting and network providers (Cloudflare and Vercel) may keep their own request logs under their privacy policies.

All connections to our services use HTTPS. Passwords are hashed with Argon2id, and app secrets and Quadrant ID refresh tokens are stored only as hashes. The saved sign-in of a connected Minecraft account can't be a hash, because it has to be used again. It is encrypted with a key that is not in the database. Sign-ins from some regions may be blocked for security or legal reasons.

No system is perfectly secure. If you find a vulnerability, please report it as described in our [security policy](https://github.com/QuadrantMC/quadrant/blob/next/SECURITY.md).

## 13. Retention

- **Account data, synced settings and notifications:** kept until you delete your account. Notifications can include the country and the sign-in method (for example password, passkey, GitHub, Discord or Microsoft) of a past sign-in.
- **Synced modpacks:** kept until you delete them, or until you delete your account and no administrator is left.
- **Synced skins:** kept until you stop syncing or delete them, or you delete your account.
- **Usage statistics:** one record per installation, kept until you turn data collection off or delete it.
- **Share codes:** kept until all uses are spent, the share is replaced, or the data it is linked to is deleted.
- **Uploaded mod files:** kept until you delete them, an administrator removes them, or you delete your account. The file itself is deleted once no account has it uploaded, usually straight away and otherwise within hours.
- **Banned files:** the record described in section 5 is kept until the ban is lifted. The file itself is not kept.
- **Reports:** the emails are kept for as long as we need them to handle the report and any dispute about it.
- **Connected GitHub, Discord and Microsoft accounts:** kept until you disconnect them or delete your account.
- **Connected Minecraft accounts:** the saved sign-in, name and ID of each are kept until you disconnect it or delete your account. Renewing or connecting again replaces the saved sign-in. An account that turns out not to have Minecraft is disconnected again straight away, and so is one that turns out not to be the account you wanted to connect again.
- **Unfinished Minecraft connections:** stop working after 10 minutes.
- **Unfinished GitHub, Discord or Microsoft sign-ins:** held in server memory only and never written to our database. They stop working after 10 to 15 minutes and are cleared from memory when the next such sign-in starts or the server restarts. This includes the provider details of an account you have not finished creating. Wrong two-factor codes entered during a provider sign-in are counted in memory per account for 15 minutes.
- **App authorization codes:** deleted after 10 minutes.
- **Access tokens:** expire after one hour.
- **Refresh tokens:** deleted after 30 days.
- **Emailed verification codes:** expire after 5 to 15 minutes.
- **IP addresses:** never written to our database. Held in memory for up to one hour for rate limiting; the country looked up for an IP is cached in memory for up to 30 days.

## 14. Children

Quadrant ID is not intended for children below the minimum age required to consent to online services in their country. If you believe a child has created an account without appropriate consent, contact us and we will delete it.

## 15. Changes to this policy

We may update this policy as Quadrant changes. The effective date at the top shows when it last changed. Every past version is available in the repository's [commit history](https://github.com/QuadrantMC/quadrant/commits/next/PRIVACY_POLICY.md). If a change significantly affects how your data is handled, we will announce it in the app or by email before it takes effect.

## 16. Contact

For questions, data requests or concerns, email [help@usequadrant.dev](mailto:help@usequadrant.dev).
