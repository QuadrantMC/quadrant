<!-- @format -->

# Privacy Policy

**Effective date:** 2 January 2027

Earlier versions of this policy are available in the [commit history](https://github.com/QuadrantMC/quadrant/commits/next/PRIVACY_POLICY.md).

This policy explains what information Quadrant collects, why, how long it is kept, who it is shared with, and the choices you have. It covers:

- the **Quadrant** desktop app and **Quadrant-Native**, together with the `quadrantmc` command-line tool (the "app");
- **Quadrant ID** accounts and the account pages at [mrquantumoff.dev/account](https://mrquantumoff.dev/account);
- the Quadrant API at `api.usequadrant.dev`, including Quadrant Share, Quadrant Sync, settings sync, synced skins, synced favorites and notes, and mod uploads;
- the website [usequadrant.dev](https://usequadrant.dev).

Quadrant is developed and operated by MrQuantumOFF ("we", "us"). For any privacy question or request, email [help@usequadrant.dev](mailto:help@usequadrant.dev).

**We do not sell your personal information, and we do not use it for advertising.**

## 1. Summary

- The app works without an account. Some features need one, such as Quadrant Sync, mod uploads and starting Minecraft from the app. Mods, modpacks and settings are stored on your computer.
- Basic **usage statistics** are on by default. You can turn them off in Settings at any time, and turning them off deletes them from our servers.
- A **Quadrant ID** account is optional. It stores your email address, username, display name and a hashed password, any GitHub, Discord or Microsoft account you connect, plus whatever you choose to sync or share.
- Accounts with upload access can **upload mod files**. Uploaded files are public to anyone who has their link.
- You can choose to sign in to Quadrant ID with **GitHub**, **Discord** or **Microsoft**. We then store which GitHub, Discord or Microsoft account is connected to your Quadrant ID (its ID and username, which for Microsoft is the account's email address). If you create your account with GitHub or Discord, you can also use the email address the provider has verified as your account's email address.
- If the app offers it to you, you can connect your **Minecraft account** to your Quadrant ID. We then store a sign-in to it, encrypted, so that your other computers don't have to ask Microsoft again. You can add a password that protects your saved Minecraft sign-in.
- If it is turned on for your account, you can have **friends** on Quadrant ID and **play together** with them. What you play goes through our server in Türkiye, which can't read it. If you and the person you play with both choose it, you connect directly instead and see each other's IP addresses. Some worlds can only be played directly. The app asks you first.
- From the account page you can permanently delete your account and download a copy of all of your account data.

## 2. Usage statistics

### What is sent

When **Collect data** is turned on, the app sends the following to the Quadrant API:

- the app version;
- your operating system (Windows, macOS or Linux);
- the number of items downloaded from Modrinth and from CurseForge;
- an **installation ID**;
- a timestamp.

The installation ID is a random identifier (a UUID) created the first time the app runs. It is **not** derived from your hardware and is never synced to your other devices. Its purpose is to keep one record per installation instead of a new record on every launch. Usage statistics are not linked to your Quadrant ID account, but shares you create while signed in record the installation they came from (see section 3).

The server records the country your request came from, as reported by our network provider (Cloudflare). If Cloudflare doesn't report one, your IP address is sent to [ipinfo.io](https://ipinfo.io) to look up the country. Your IP address is **not stored**. If no country is found, the server records "unknown".

### When it is sent

The app sends this data each time it starts, after you share a modpack with Quadrant Share, and when you turn the setting on. Nothing is sent while the setting is off.

### What is public

The usage figures are published at [usequadrant.dev/usage](https://usequadrant.dev/usage). The public view lists each installation's version, operating system, download counts and country, without installation IDs.

The record for a single installation can be viewed at `usequadrant.dev/usage/<installation ID>` by anyone who knows that ID. The app links to your own record in Settings. Treat your installation ID like a private link, and don't share it.

### Your choices

- Usage statistics are **on by default**. You can turn them off at any time in **Settings → Collect data**, or with `quadrantmc settings set collectUserData false`.
- Turning the setting off, or choosing **Delete your usage data**, deletes your installation's usage record and any anonymous Quadrant Share link it created.
- If you turn the setting off on another device and the change reaches this device through settings sync, your server record is not deleted. Use **Delete your usage data** on the device itself.
- Builds made without our API key (for example, one you compile yourself) don't report usage when they start, and our server refuses usage statistics from them.

### Retention

Each installation has one record, which is overwritten every time new data is sent. The record is kept until you delete it as described above.

## 3. Quadrant Share

Quadrant Share creates a short code that other people can use to import your modpack.

- **What is stored:** the modpack manifest (its name, Minecraft version, mod loader and the list of mods with their download links, including links to uploaded mod files), the share code, and how many times the code can still be used.
- **Who can see it:** anyone who has the code. They can view the modpack on usequadrant.dev or import it in the app.
- **What it requires:** Quadrant Share requires usage statistics to be on, because each share is tied to your installation ID. When you are signed in, the share is tied to both your account and your installation ID.
- **Retention:** a share is deleted once all of its uses are spent, when you create a new one on the same computer with the same account (or, for anonymous shares, while signed out again), or when you delete your usage data (for anonymous shares) or your account (for account shares).
- **Statistics:** we count how many shares have ever been created and publish that number at [usequadrant.dev/usage](https://usequadrant.dev/usage). The count doesn't say who shared or what, and it stays when a share is deleted.

## 4. Quadrant ID

### Account information

To create an account, we collect:

- **an email address:** to verify that you control it (or, if you sign up with GitHub or Discord, to rely on their verification), to reset your password, and to send security notices such as new sign-ins or email address changes;
- **a username:** public to other Quadrant users. Other people use it to invite you to a Quadrant Sync modpack or to ask you to be a friend;
- **a display name:** shown in your account and to the people you sync modpacks with;
- **a password:** stored only as an Argon2id hash. Our servers receive your password when you create your account, sign in or confirm a change, use it only for that, and never store it in readable form. If an administrator resets your password for you, they know the new one until you change it.

We also store which groups your account is in. They decide your limits and which features you see. An administrator can put you in a group, and some groups are given to a random share of all accounts, for example to try out a new feature.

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

We turn this on for one group of accounts after another, so the app may not offer it to you yet. Where it does, there is a "Minecraft accounts" card on its Account page. When you sign in to Quadrant ID from the app, the page that asks for your permission already lists access to your Minecraft accounts (`minecraft:access`), even if the app doesn't offer this to you yet. We ask then so that you don't have to sign in again later. It covers only Minecraft accounts that you connect yourself. Until you connect one, it gives access to nothing, and the app contacts none of the services named here. Connections you made while it was offered stay until you disconnect them, which your account page can do as well.

Where it is offered, you can connect the Microsoft accounts you play Minecraft with to your Quadrant ID from the app, up to ten. What follows applies to each of them. This is optional and separate from signing in to Quadrant ID with Microsoft: neither does the other. Once one is connected, every computer signed in to your Quadrant ID can start a Minecraft session with it without another Microsoft sign-in.

- **What we ask Microsoft for:** permission to sign in to Xbox Live as you and to keep that permission while you are away (the `XboxLive.signin` and `offline_access` permissions). Minecraft accounts use Xbox Live to sign in. We don't get your Microsoft password, and this permission doesn't cover your mail or files.
- **What we store:** a saved sign-in (a Microsoft refresh token), encrypted; whether it has a password; your Minecraft name and ID (UUID), so we can show which account is connected; whether it is the one to play with by default; whether Microsoft still accepts the sign-in; and when it was connected and last changed.
- **What Quadrant can do with it:** without a password, our server can decrypt the saved sign-in and use it to renew it with Microsoft. It does so when one of your computers asks for a Minecraft session, and gives that computer a short-lived Microsoft access token. The encryption key is kept apart from the database, so a copy of the database alone is of no use to anyone. But we, or someone who took over our server, could use the saved sign-in.
- **The optional Minecraft password:** it protects your saved Minecraft sign-in. The app encrypts the sign-in on your computer before we store it, and the password never leaves your computer. We can't read what we store then. There are limits:
  - Our server still handles the readable sign-in in memory when you connect the account and each time a computer renews it, because Microsoft only accepts it together with our app's secret. It doesn't store or log it. So this is not end-to-end encryption.
  - A short or common password can be guessed by someone who has both our database and our encryption key.
  - We can't recover a forgotten password. Connect the Minecraft account again instead.
- **On your computer:** the app keeps the Minecraft session in memory only, and hands it to the game when you play. It also keeps your player's name and ID, as described in section 10. With a password, the key that opens the saved sign-in is stored in your operating system's secure credential store, unless you choose to be asked every time. The password itself is never stored. The key is deleted when your sign-in to Quadrant ID ends, you disconnect the account or you choose to be asked every time.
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

Your IP address is never written to our database. It is held in server memory for rate limiting (up to one hour), and the country looked up for it is cached in memory for up to 30 days. Your session token contains your IP address, your country, and what your browser says about itself (its name and version, and your operating system). It expires 6 hours after it was issued, or 30 days if you chose "Remember me". While you use the account pages, they replace it with a new one that carries the same details, so you stay signed in until you sign out or stop using them for that long.

If email notifications are turned off, notices about sign-ins (the sign-in method and country), apps you sign in to and changes to your account are saved as notifications in your account instead of being emailed. Some emails are always sent: codes, and a message when you create or delete your account, when a passkey or a GitHub, Discord or Microsoft account is added, when your email address changes and when your password is reset. Notices about your Minecraft accounts are always saved as notifications, and emailed too if email notifications are on.

### Cookies and local storage

The account pages keep your session token in your browser's local storage. The API may also set one strictly necessary cookie, `quadrant_id_token`, to keep you signed in. We do not use advertising or tracking cookies.

When you start signing in with GitHub, Discord or Microsoft, the account pages set one more strictly necessary cookie, `qid_social_state`. It holds a random value that lets us check that the answer from the provider belongs to the sign-in your browser started. It expires after 10 minutes and is removed as soon as you come back from the provider. If you cancel at the provider or do not come back, it expires by itself. It is not set when you connect a provider from your account page.

For the same round trip, and also when you connect a provider from your account page, the page keeps the provider you chose, whether you are signing in or connecting, the page to return to and your "remember me" choice in your browser's session storage. It is removed when you return from the provider, or, if you still have to enter a two-factor code or finish creating your account, once you are signed in. If you do not finish, it is cleared when you close the tab.

In the app, your sign-in tokens are stored in your operating system's secure credential store (Windows Credential Manager, macOS Keychain or the Linux Secret Service). They are removed and revoked when you sign out. The key for a Minecraft password, if you use one, is stored there too (see "Connecting a Minecraft account").

## 5. Quadrant Sync, settings sync, synced skins, favorites and notes, and mod uploads

These features require a Quadrant ID.

- **Quadrant Sync** stores each synced modpack's name, Minecraft version, mod loader, mod list and the time it was last synced.
  - Every member of a modpack can see its contents and the usernames of the other members. Its administrators also see who was invited and hasn't answered yet.
  - When someone changes, deletes, joins or leaves the modpack, the other members are notified with that person's display name. When someone invites or removes you, you are notified with theirs.
  - We publish statistics about all synced modpacks together at [usequadrant.dev/usage](https://usequadrant.dev/usage): how many there are, and which mods are in the most of them. They never name a modpack or a person. A mod is named only if it is from Modrinth or CurseForge and is in synced modpacks of at least three accounts. Mods from other websites and uploaded mod files are never named.
- **Settings sync** is on by default when you are signed in. It stores a selected set of app preferences: data collection, enabled mod sources, news feeds, theme, interface scale, cache duration and similar options, and which page of the app you last opened.
  - Only you can read it, in the app and in other apps you give access to it (see section 6). It isn't encrypted in a way that keeps us from reading it.
  - It never includes your installation ID, file paths, your Minecraft folder's location, the groups and icons of your modpacks, or how your games start, such as Java, memory, commands and environment variables.
  - You can turn it off in Settings.

### Synced skins

You can keep some of your Minecraft skins with your Quadrant ID, so that they are on all your computers and on your account page. We never upload a skin by ourselves: you pick each one in the app, or add it on your account page.

- **What is stored:** the skin's picture, a fingerprint of it (a SHA-512 hash of its pixels), its name, whether its arms are slim, and when you added it and last changed it. We draw the picture anew from its pixels, so nothing else that was in your file is kept. We don't store which Minecraft account wears it.
- **Who can see it:** only you, in the app, on your account page at mrquantumoff.dev, and in other apps you give access to your synced data. The pictures aren't encrypted in a way that keeps us from reading them: we, or someone who took over our server, could look at them. Our administrator tools don't show them.
- **On your computers:** when you open the skins in the app, it gets the synced ones and keeps them as described in section 10.
- **How long:** until you stop syncing a skin, delete it in the app or on your account page, or delete your account. If you delete a synced skin in the app while it can't reach our server, it is deleted from our database the next time the app syncs your skins, or as you sign out. If the app can't reach our server then either, or your sign-in ends in another way before that, the skin stays with your Quadrant ID, and the app gets it again after your next sign-in. You can then delete it again in the app or on your account page. Your computers keep their copies until you delete them there. A browser in which you opened your skins can keep their pictures in its cache for up to a year, even after you delete a skin or sign out, unless you clear the cache.

### Synced favorites, notes and tags

The app keeps your favorites with your Quadrant ID, and the notes and tags you write about synced modpacks and the mods in them, so that they are on all your computers. This is on by default when you are signed in. You can turn it off in Settings. If another Quadrant ID was synced on the same computer before, nothing is uploaded: syncing is off then until you turn it on, and only after that do the favorites and notes on that computer go to the new Quadrant ID too.

- **What is stored:** for each favorite, where the project is (Modrinth or CurseForge), its ID, name, type and icon address, and when you added it. For each note, its text and tags, the ID of the synced modpack and, for a note about a mod, where that mod is from and its ID, and since when it is gone if you deleted it from the modpack. Don't write passwords or other secrets in a note.
- **What isn't:** notes about a modpack that isn't in your Quadrant Sync, and about a mod that was added from a plain link or a file on your computer. They stay on your computer. If you put the modpack in Quadrant Sync later, its notes follow.
- **Who can see it:** only you, in the app and in other apps you give access to your synced data (see section 6). The other members of a synced modpack don't see your notes, tags or favorites, and they are never in a share code or an exported modpack. They aren't encrypted in a way that keeps us from reading them: we, or someone who took over our server, could. Our administrator tools don't show them.
- **How long:** until you delete them in the app or delete your account. The notes about a modpack are also deleted from our database when you leave it, are removed from it, or it is deleted from Quadrant Sync. What you delete while the app can't reach our server is deleted there with the next sync. A note about a mod that you take out of a modpack stays with your Quadrant ID for at least 30 days from the next sync, in case the mod comes back. Then the next sync deletes it, unless another of your computers still has the mod. If you turn syncing off or sign out before that, it stays.
- **How to delete all of it:** with "Delete favorites, notes and tags from Quadrant ID" in Settings. That turns syncing off on that computer, and on the others when they next sync. That includes one where you are signed out now and sign in later, unless you turned syncing on again somewhere by then. Turning syncing off alone deletes nothing from your Quadrant ID. Your computers keep their copies until you delete them there.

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

### Friends

We turn friends on for one group of accounts after another, so you may not see them yet. You have no friends, and nothing of this is stored, until you ask somebody, accept their request or block them, on the app's Friends page or the website's account page.

- **What is stored:** who asked whom to be a friend, whether they accepted and when, and whom you blocked and when.
- **Who can see it:** you and the other person see each other's username and display name, in the app and on the account page. Nobody else sees who your friends are. Whoever knows your username can ask you, unless you blocked them. People you block aren't told: to them it looks as if you hadn't answered.
- **How long:** a request until it is answered or taken back, a friendship until either of you ends it, and a block until you lift it. All of it goes when one of the two accounts is deleted.

### Playing together

With this, which we turn on separately, you can let others into a world on your computer, or join theirs, from the app. Before you let others in or join them for the first time after you signed in, the app asks how you want to connect. Nothing is sent to us about a world before you choose to let others in, and nobody gets in whom you didn't invite or accept.

- **What is stored while your world is open:** the world's name, its Minecraft version and mod loader, the modpack's name and number of mods, who may see it, a one-way hash of its code, who was invited, asks, is in or was refused, and a public key for you and for each guest, made anew each time. For whoever allows direct connections, we also store an ID for that, made anew each time too. It isn't an IP address. We don't store the world or the list of mods.
- **Who can see it:** the people you invite, those you accept and, if you choose so, all of your friends see what you play and your username and display name. So does whoever joins with the link or the code, before you let them in. You see who asks and who is in.
- **How long:** until you close the world or stop letting others in. If your app is gone without saying so, the world counts as closed after 90 seconds, and its record is deleted shortly after. We keep no history of who played with whom.
- **The connection:** what you play goes through our relay, which runs on our server in Türkiye, unless you connect directly. We decide for each account whether the worlds it opens may use the relay for the game. In a world that may not, you can only play directly. The relay then carries what sets up the connection, the modpack's list and, for moments while the direct way is missing, a little of the encrypted game. Either way it is encrypted between your computer and your friend's, so the relay can't read it. The relay sees the IP address of everybody who is connected, when, and how much is sent, needs that to pass it on, and stores none of it. For such a world it also counts, for up to an hour and only in memory, how often the host and the guests connected. Unless you both allow direct connections, the people you play with don't see your IP address, and you don't see theirs. None of these connections go through a proxy that you set.
- **Direct connections:** off until you choose them, in Settings or for one world when the app asks, and used only between a host and a guest who both did.
  - **What the other person sees:** once the guest is let in, your app and theirs tell each other their IP addresses, including those in your home network and of a VPN. They do so to look for a direct way, so you see each other's addresses even if they find none and the game goes through our relay or, in a world that can't use it, doesn't start. An IP address can show your city and internet provider. If you share a link, the other person can be somebody you don't know.
  - **Your router and the internet:** your app may ask your router to open a port, which can stay open for up to two hours after you play. While you let others into your world with direct connections allowed, anybody on the internet who finds the port that your app uses can learn your computer's IP addresses from it, including those in your home network. They can't get into your world that way.
  - **What our relay does:** it tells each app what its IP address looks like from outside, and carries the encrypted game while there is no direct way, if the world may use the relay. The guest always gets the modpack through it. It sees and stores no more than what is said above.
  - **Turning them off:** you can do that in Settings. It counts from the next world you open or join. For a world that can only be played directly, the app then asks you each time. A direct connection that is there stays until you leave or close the world, even if you block the host. Whoever saw your IP address before still knows it.
- **What guests get from you:** your modpack's name and list of mods with their links, and the names of files that only you have, straight from your computer through that connection. The files themselves aren't sent. In the world they see what every player on a Minecraft server sees.

## 6. Signing in to other apps with Quadrant ID

Other applications can let you sign in with Quadrant ID. Before an app gets access, you are shown which permissions it is asking for. The page that asks you loads the app's logo from an address the app chose, so that website receives your IP address even if you refuse. Depending on what you approve, the app may receive:

- your account ID;
- your display name and username, your account's limits, which features are turned on for it, and whether email notifications and two-factor authentication are on;
- your email address;
- your Quadrant Sync modpacks, synced skins, synced favorites, notes and tags, friends, shares, uploaded mods, synced settings and notifications. An app that may read or change your synced modpacks may do the same with your synced skins, favorites, notes and tags, with your friends, requests and blocks, and with the worlds you open or join. An app that may change your synced modpacks or shares may also upload and delete mod files on your behalf. An app that may read your synced modpacks can also see the list of mods you uploaded. An app that may read and change both your synced modpacks and your shares may also read and change your synced settings.
- access to the Minecraft accounts you connected: to play as you, to change your skin, cape and Minecraft name, and to connect or disconnect accounts. We allow this only for our own Quadrant app.

Resetting or changing your password, or changing your email address, revokes access for every app at once. To revoke a single app, sign out of it if it offers that option, or ask us to revoke it. An app has to renew its access every hour, and loses it if it doesn't do so for 30 days. Once an app has received your data, its use of that data is governed by that app's own privacy policy.

## 7. Your rights and choices

From your account page you can:

- **view and edit** your username, display name, email address and notification preferences;
- **connect or disconnect** a GitHub, Discord or Microsoft account;
- **disconnect** the Minecraft accounts you connected;
- **delete your account:** this permanently deletes your account and everything linked to it, including passkeys, connected GitHub, Discord and Microsoft accounts, your connected Minecraft accounts and their saved sign-ins, two-factor settings, notifications, app grants, synced settings, synced skins, synced favorites, notes and tags, friends, requests, blocks, an open world, account shares, your mod uploads, your Quadrant Sync memberships, and synced modpacks that would be left without an administrator. If you have an active subscription, cancel it before deleting your account. Our database backups still have the data for about six days after that (see section 13).

**Download a copy of your data** from the account page, as a JSON file. If you can't sign in, email [help@usequadrant.dev](mailto:help@usequadrant.dev). The copy has your account, its groups and limits, synced modpacks, synced skins with their pictures, synced favorites, notes and tags, friends, requests and blocks, the world you have open and whether you allowed direct connections to it, synced settings, notifications, passkeys (without key material), connected GitHub, Discord and Microsoft accounts (provider, username and date, without the provider's account ID), your connected Minecraft accounts (name, ID, date, which one is the default and whether it has a password, without the saved sign-ins), app grants, shares with the installation ID they came from, and the list of mods you uploaded.

Usage statistics are tied to an installation, not to an account. Deleting your account does not delete them; turn them off in the app as described in section 2. Notifications that other members already received about your activity in a shared modpack remain in their accounts. A mod file you uploaded stays available if another account uploaded the same file.

Depending on where you live, you may have additional rights, such as the right to object to or restrict processing, or to lodge a complaint with your local data protection authority. To exercise any right that the account page doesn't cover, email [help@usequadrant.dev](mailto:help@usequadrant.dev).

## 8. Who we share data with

We share data only as described in this policy:

- **Email delivery:** our email provider receives your email address and the content of the messages we send you.
- **Cloudflare:** our API and file storage are served through Cloudflare, which processes requests to them (including your IP address) to deliver and protect the service. usequadrant.dev is served through Cloudflare too, and uses Cloudflare Web Analytics, as described in section 11.
- **ipinfo.io:** may receive the IP address of a sign-in or a usage report to look up its country, as described in sections 2 and 4.
- **GitHub, Discord and Microsoft:** only if you choose to sign in with or connect one of them. Your browser is sent to the provider, so the provider receives your IP address and browser details directly, as on any visit to it. Our server then exchanges a one-time code with the provider to read the details listed in section 4. That request comes from our server and contains our app's ID and secret, the code and our return address. The provider learns that you signed in to Quadrant ID and when; we send it none of your Quadrant data.
- **Microsoft, for Minecraft:** only if you connect a Minecraft account. Our server sends Microsoft the one-time code or the saved sign-in together with our app's ID and secret, and nothing else about you. Microsoft learns when you connect the account and when a sign-in is renewed.
- **Vercel:** hosts mrquantumoff.dev and runs Vercel Web Analytics and Speed Insights on it. These collect aggregated page-view and performance data without cookies.
- **Apps you authorize:** receive only the information you approve (see section 6).
- **Other Quadrant users:** can see your username, the display name used in shared modpacks, and the content of modpacks you sync with them or share codes for. Your friends, and whoever you let into a world, see what section 5 says. Somebody you play with sees your IP addresses only if you both allowed direct connections. Anyone with the link can download the mod files you upload.
- **Quadrant administrators:** can view and manage account details (email address, username, display name, whether email notifications and two-factor authentication are on, your passkeys' labels and dates, group membership, limits, how many modpacks you sync, how many app sign-ins are active, and the mod files you uploaded) to provide support and enforce the [Terms of Service](https://usequadrant.dev/terms). They can also set a new password, turn off two-factor authentication, remove passkeys, sign you out everywhere and delete the account. The administrator tools do not show your connected GitHub, Discord, Microsoft or Minecraft accounts, your synced skins, your favorites and notes, or the contents of your synced modpacks or settings.
- **Legal requirements:** we may disclose information if the law requires it.

## 9. Third-party services the app connects to

To do its job, the app connects directly to these services. We operate none of them except our blog. Each one receives your IP address and the requests needed for the feature you are using, under its own privacy policy:

- **Modrinth** (`modrinth.com`): searching, browsing and downloading mods with their icons and pictures, looking for updates of what you have installed, and identifying the files of mods, resource packs, shaders and data packs you already have. To look for updates, the app names the projects you have from there, with your Minecraft version and mod loader. To identify files, it sends their hashes, not the files themselves. Only Modrinth is also asked for the list of Minecraft versions, each time the app starts and when a page needs it, even if Modrinth is off in Settings. That request says nothing about you.
- **CurseForge** (`curseforge.com`, `forgecdn.net`): the same, using file fingerprints.
- **KDE's search (KRunner):** on KDE Plasma, the deb, rpm and AUR packages of Quadrant add your modpacks to the results of the desktop's search. Quadrant sends nothing of what you type there, with one exception: after the word "mod" or "mods" (also in Ukrainian or Turkish), it searches Modrinth and CurseForge for what follows, even while the app is closed. It asks only those that are on in Settings.
- **Where a modpack has its files:** a modpack that you install can name files on GitHub (`github.com`, `raw.githubusercontent.com`) and GitLab (`gitlab.com`). One that was exported from Quadrant, or that you get with a share code or through Quadrant Sync, can name any other website too. The app shows you these before it downloads anything from them, and doesn't update a synced modpack by itself if that adds or changes such a mod. The app downloads the files straight from there, so these sites, and any site they send the download on to, receive your IP address and which files you ask for.
- **Prism Launcher metadata** (`meta.prismlauncher.org`): Minecraft and mod loader version information.
- **GitHub:** downloading app updates. The app asks the Quadrant API whether an update is available, when it starts and then about every five minutes while it runs. It sends your current version, channel, platform, architecture and the kind of package you installed, and nothing else about you. If there is an update, it downloads the installer from GitHub right away, and installs it when you say so. Copies that a package manager or a store keeps up to date don't ask.
- **Xbox Live and Minecraft's services** (`xboxlive.com`, `minecraftservices.com`, run by Microsoft and Mojang): only if you connected a Minecraft account, and only while the app offers it to you. To start a Minecraft session, the app sends Xbox Live a short-lived Microsoft access token, and Minecraft's services the Xbox Live token it gets for that. It then reads your Minecraft name and ID, and what your player wears. If you change your skin or cape, it sends Minecraft's services the picture of the skin and whether its arms are slim, or which of your capes to show. The app draws the picture anew first, so nothing else that was in your file is sent. They learn your IP address and that you signed in through Quadrant. The [Microsoft Privacy Statement](https://www.microsoft.com/privacy/privacystatement) covers them.
- **Minecraft's pictures** (`textures.minecraft.net`, run by Mojang): only together with the above, to get the pictures of the skin and the capes that your player has.
- **Where Minecraft and mod loaders come from:** only if the app has a Play page, from which it can start Minecraft itself. We turn that on for one group of accounts after another, and later for everybody. Starting Minecraft needs a Quadrant ID. The app downloads the game and what it runs with straight from those who publish it, and asks them which versions there are when it needs to know, for example when you open the Play page's version lists or a game's Java options, or start a game. They receive your IP address, which files you ask for, and that Quadrant asks for them, with its version. Adoptium, Azul and IBM also learn your operating system and type of processor. The app sends them nothing else about you, and nothing about your accounts or your mods.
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
- **Minecraft servers in a game's list:** only if the app has a Play page, and only when you look at the list there or ask `quadrantmc` about a server. The app looks up where the server is with your computer's DNS server. Then it asks the server for its version, its icon and how many people play on it, as Minecraft's own list does. The server receives your IP address, also if you set a proxy (section 10).
- **mclo.gs** (`api.mclo.gs`): only when you share a log of a game and confirm it. The app sends the log, with the crash report if you want that, the versions of Minecraft and the mod loader, and Quadrant's version. Before that it takes out, on your computer, your sign-in, the names and IDs of your Minecraft accounts, your computer's user name in folder names, IP addresses, the address of a server where the game says that it connects to it, and e-mail addresses. You can read exactly what will be sent first. Chat messages, other players' names, a server's name anywhere else, and the names of your worlds and mods can be in a log and are not taken out. Anyone with the link can read it. The site deletes a log 90 days after it was last read, and you can delete it sooner from the app.
- **Discord**, only if you turn on "Show your game in Discord" in Settings, which is off at first. While a game runs, the app gives the Discord program on your computer the name of the modpack or game, the Minecraft version, the mod loader and when you started. Discord shows that on your profile under its own privacy policy. The app never gives it your player name, a server or a world.
- **Minecraft itself**, once it runs, connects to Mojang's services and to the servers you play on, as it does from any launcher. Mods can connect to more.
- **blog.mrquantumoff.dev**, our own blog: the news in the app, which it gets each time it starts. The blog receives your IP address and the app's version.

The app does not use crash reporting, advertising or any other analytics services. It connects to a Microsoft or Minecraft account only if it offers that to you and you connect one yourself.

## 10. Data stored on your device

The app stores its settings and your installation ID in its data folder on your computer. It keeps the mods and packs it downloads in a cache, in the folder `mrquantumoff.dev` in your system's cache folder. When the app starts, it deletes those that weren't used for 30 days. You can change the number of days in Settings.

The app also creates and changes files in your Minecraft folder, which is how it installs mods, modpacks, resource packs and shaders. When you apply a modpack, the app replaces your `mods` folder with a link to that modpack, and backs up an existing `mods` folder first. When you stop using the modpack, it puts that `mods` folder back. It puts the modpack's resource packs and shaders beside your own, leaves a file of yours with the same name as it is, and takes only its own files back when you stop using the modpack. If you have Prism Launcher, the app finds its folder and reads which instances are there. It changes one of them only when you apply a modpack to it or take it off again, rename or delete a modpack that it uses, or install, change or delete packs in it.

The app prints its own log to the console only. The log is never saved to a file or uploaded. If the app itself crashes, it saves a report as `crash.log` in its data folder, with the app's version, the error and where in the app it happened. The error can name folders on your computer. The report is never uploaded and stays until the next crash replaces it or you delete it.

When you export a modpack or a game, the app writes a file where you choose and sends it to nobody. Besides the mods it has what you pick, such as worlds, mods' settings, your list of servers or screenshots. The app leaves out logs, crash reports and the files in which mods are known to keep sign-ins. Worlds and other files can still have the names and IDs of players, and settings and commands can have passwords, so look at what you picked before you give the file to others.

A modpack, a resource pack, a shader, a game, a world, a data pack or a screenshot that you delete goes into a folder called `.quadrant-deleted` on the same drive, so that you can put it back for 30 days. The app deletes it for good the next time it starts after that. If the drive has less than 2 GB free when the app starts, the oldest of these things go sooner. You can also delete them for good yourself. Single mods, skins and recordings that you delete are gone from your computer at once.

If you choose a picture of your own as an icon, the app keeps a small copy in the folder `icons` in its data folder, and deletes it at a later start once nothing uses it. A desktop shortcut that you add has the name of the game or modpack and stays until you delete it.

If you set a proxy in Settings, the app keeps its address and your name for it in its settings, and the password in your operating system's secure credential store. None of them is uploaded, not even with settings sync. The proxy gets the name and the password when the app connects through it. Not everything uses the proxy. The app connects without it to the Minecraft servers in a game's list, to our relay for playing together and, if you both allowed direct connections, to the computer of the person you play with. The programs it starts, such as Minecraft and the installers of Forge and NeoForge, connect on their own. The other side then sees your own IP address.

While you are signed in, the app stays connected to our API for as long as it runs, also in the tray, to get new notifications and changes to your synced modpacks. It syncs your settings, and your favorites, notes and tags, every two minutes unless you turned that off (for favorites and notes it then only asks our API once after each start whether it can keep them), and asks about once an hour which features are turned on for your account. It keeps that answer until you sign out. While nobody is signed in, it asks our API when it starts and then about once an hour which features are turned on for everybody, and keeps the answer. That request says nothing about you or your installation. As with any request, our server receives your IP address and the app's version.

Your favorites are in the app's settings, and your notes and tags in a hidden file in the folder of each modpack. While you sync them, the file `library.json` in the data folder also has your account ID and the favorites, notes and tags your Quadrant ID had at the last sync. It stays when you sign out or turn syncing off, so that the app knows what changed when you sync with the same Quadrant ID again. It is replaced when you sync with another one, and goes when you delete all of it from your Quadrant ID. A note about a mod stays in the modpack's file for about 30 days after you delete the mod, in case it comes back. Only time in which the app runs now and then counts, and of a longer break a week, so it stays longer on a computer that you rarely use. While you sync your notes, it also goes from your Quadrant ID, 30 days after the app last told it that the mod is gone, unless another of your computers still has the mod. To delete such a note sooner, delete it before the mod. The file with a modpack's notes also has the ID of the account they were synced with. The app's settings keep the ID of the account that was synced last, to notice when it is another one.

If you connected Minecraft accounts, the app keeps this on your computer as well. We don't receive any of it, except the skins you choose to sync.

- The ID numbers that our server gave the connections, in the app's settings. They name nobody, and go when you sign out of Quadrant ID or disconnect the accounts.
- Your skins, as pictures in the folder `skins` in the data folder: the ones you added, the ones you synced on another computer or your account page, and what your players wore when the app looked. They stay until you delete them. A file next to them says how wide each skin's arms are and which cape it was worn with, and, until you sign out of Quadrant ID, which skin each player was last seen in, with a fingerprint of its picture, and which skins are synced: your account ID, and each skin's fingerprint, name and arms as they were at the last sync. A synced skin that you deleted while it couldn't be synced is noted there by its fingerprint until it is deleted from our database too. If Minecraft asked for a pause between changes, the file also keeps the player's ID for the few minutes of the pause. The ID goes when the app next starts or changes the file after that.

If you use the app's Play page, it keeps the following on your computer too. None of it is uploaded, except for a log that you share yourself (section 9).

- A game folder and options for each modpack or Minecraft that you play there, in the data folder or in the folder you choose for them in Settings. Your worlds are in there. A modpack's worlds stay when you delete only the modpack. If you move the games to another drive, the old copies stay in a folder called `instances-old-1` or similar until you delete them. The game's files, mod loaders and Java, which all of them share, are in the data folder.
- For up to 100 worlds of others that you joined: the username of whose it was, the name of the modpack, and which modpack and game here belong to it, so that the next time makes no second copy. They stay when you sign out.
- Backups of your worlds, in the folder `backups` of the game. The app makes them when you ask for one, and by itself before a game starts with other mods or another version than a world was last played with, unless you turn that off. Of those it made by itself, it keeps the last three of each world. To know when to make one, it keeps when each of the last 500 games started and ended, with which Minecraft version and mod loader, and a fingerprint of its mods.
- When you last played each of them, and for how long in total. This goes once you have deleted both the worlds and the modpack.
- If you chose a Minecraft account for one of them, the ID (UUID) of that account. It stays when you sign out or disconnect the account, until you choose again or delete the worlds.
- Small copies of the screenshots you look at in the app, in its cache folder. The app deletes them when it starts, once they are 60 days old. Until then a copy stays even if you delete the screenshot.
- What the game printed the last time you played each of them, in up to two files of about 8 MB each next to its game folder. If it printed more, only the end is kept. The app takes the access token of your Minecraft session out first. The game writes your player name there, and possibly chat messages and server addresses. The files go when they are replaced or you delete the worlds. The game keeps logs and crash reports of its own in its folder. If Java itself crashes, the app takes the access token out of Java's report before showing it to you.
- The recordings you make to find out what is slow in a game, as Java Flight Recorder files next to its game folder. They can contain your computer's user name and the names of folders on it. The access token of your Minecraft session, your environment variables and the list of other programs that run are left out. They stay until you delete them or the worlds.
- For each log you shared on mclo.gs: its link, the name of what you played, when you shared it, and the code that can delete it from the site. They go when you delete the log from the site in the app.
- The name and ID (UUID) of each Minecraft account you played with or checked on this computer, and when that was, in your operating system's secure credential store, so that you can play offline. They are deleted when your sign-in to Quadrant ID ends or you disconnect the Minecraft account. While a game runs, the name is also in a file next to its game folder. If you close Quadrant before the game, that file stays until you open Quadrant again.

## 11. Websites

- **usequadrant.dev** counts its visits with Cloudflare Web Analytics. We set no cookies there and use no advertising. Fonts are served from our own server.
  - Cloudflare adds a small script to the pages. It reports the address of the page you visit, the page that linked you there, how fast the page loaded, and your browser and operating system. Cloudflare also sees your IP address, as on every request to the site, and shows us the country. We only see totals.
  - The script stores nothing on your device: no cookies and no local storage.
  - It does not run on `usequadrant.dev/usage/<installation ID>` or on the checkout page. On a page for a shared modpack, the address it reports contains the share code.
  - You can block `static.cloudflareinsights.com` in your browser. The site works the same without it.
  - To offer the right installer, the download button checks your browser's reported operating system and architecture on your device.
  - Modpack pages load pictures from Modrinth and CurseForge, which receive your IP address. If you download mods there, files on Modrinth come directly from Modrinth. Files on CurseForge come through our server, so CurseForge doesn't receive your IP address for those.
- **mrquantumoff.dev** uses Vercel Web Analytics and Speed Insights, as described in section 8.

## 12. Server logs and security

The Quadrant API logs each request's method, path, response status and duration, for operating and debugging the service. **It does not log IP addresses or query strings.** The relay for playing together logs when somebody connects and leaves, with the beginning of the key made for that time, and no name or IP address. It doesn't log who connects directly. IP addresses are held in memory for up to an hour to limit abuse, for example to cap repeated sign-in attempts. Our hosting and network providers (Cloudflare and Vercel) may keep their own request logs under their privacy policies.

All connections to our services use HTTPS. Passwords are hashed with Argon2id, and app secrets and Quadrant ID refresh tokens are stored only as hashes. The saved sign-in of a connected Minecraft account can't be a hash, because it has to be used again. It is encrypted with a key that is not in the database. Sign-ins from some regions may be blocked for security or legal reasons.

No system is perfectly secure. If you find a vulnerability, please report it as described in our [security policy](https://github.com/QuadrantMC/quadrant/blob/next/SECURITY.md).

## 13. Retention

- **Account data, synced settings and notifications:** kept until you delete your account. Notifications can include the country and the sign-in method (for example password, passkey, GitHub, Discord or Microsoft) of a past sign-in.
- **Synced modpacks:** kept until you delete them, or until you delete your account and no administrator is left.
- **Synced skins:** kept until you stop syncing or delete them, or you delete your account.
- **Synced favorites, notes and tags:** kept until you delete them or your account. Notes about a modpack also go when you leave it or it is deleted from Quadrant Sync. The note about a mod goes at least 30 days after the last of your computers that sync deleted the mod.
- **Friends, requests and blocks:** kept until they are ended, answered or lifted, or one of the two accounts is deleted.
- **Worlds open to others:** kept while they are open, and deleted shortly after.
- **Usage statistics:** one record per installation, kept until you turn data collection off or delete it.
- **Share codes:** kept until all uses are spent, the share is replaced, or the data it is linked to is deleted.
- **Uploaded mod files:** kept until you delete them, an administrator removes them, or you delete your account. The file itself is deleted once no account has it uploaded, usually straight away and otherwise within hours.
- **Banned files:** the record described in section 5 is kept until the ban is lifted. The file itself is not kept.
- **Reports:** the emails are kept for as long as we need them to handle the report and any dispute about it.
- **Connected GitHub, Discord and Microsoft accounts:** kept until you disconnect them or delete your account.
- **Connected Minecraft accounts:** the saved sign-in, name and ID of each are kept until you disconnect it or delete your account. Renewing or connecting again replaces the saved sign-in. An account that turns out not to have Minecraft is disconnected again straight away, and so is one that turns out not to be the account you wanted to connect again.
- **Unfinished Minecraft connections:** stop working after 10 minutes.
- **Unfinished GitHub, Discord or Microsoft sign-ins:** held in server memory only and never written to our database. They stop working after 10 to 15 minutes and are cleared from memory when the next such sign-in starts or the server restarts. This includes the provider details of an account you have not finished creating. Wrong two-factor codes entered during a provider sign-in are counted in memory per account for 15 minutes.
- **App authorization codes:** deleted when used. Unused ones stop working after 10 minutes and are deleted within about an hour after that.
- **Access tokens:** expire after one hour.
- **Apps signed in to your account, the Quadrant app included:** for each sign-in and each renewal (about once an hour while the Quadrant app runs), we store which app it is, its permissions and the time. Each record is deleted after 30 days.
- **Emailed verification codes:** expire after 5 to 15 minutes.
- **Database backups:** we back up our database every 12 hours and keep the last 12 backups, so that we can restore it after a failure. Anything that is deleted from our database, usage statistics included, is gone from the backups about six days later.
- **IP addresses:** never written to our database. Held in memory for up to one hour for rate limiting, and by the relay for playing together for as long as you are connected to it; the country looked up for an IP is cached in memory for up to 30 days.

## 14. Children

Quadrant ID is not intended for children below the minimum age required to consent to online services in their country. If you believe a child has created an account without appropriate consent, contact us and we will delete it.

## 15. Changes to this policy

We may update this policy as Quadrant changes. The effective date at the top shows when it last changed. Every past version is available in the repository's [commit history](https://github.com/QuadrantMC/quadrant/commits/next/PRIVACY_POLICY.md). If a change significantly affects how your data is handled, we will announce it in the app or by email before it takes effect.

## 16. Contact

For questions, data requests or concerns, email [help@usequadrant.dev](mailto:help@usequadrant.dev).
