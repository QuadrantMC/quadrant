//! What the pictures show in place of the account, the blog and Quadrant
//! Sync, none of which are asked. The packs are the sandboxes'.

use quadrant_core::{
    account::{
        id::AccountInfo,
        quadrant_sync::{ModpackOwner, SyncedModpack},
        social::Friends,
    },
    models::{ModLoader, ModType, Notification},
    pack_file::missing::MissingFile,
    rss::Article,
};

use crate::snackbar::SnackbarKind;

/// The sandbox's applied modpack.
pub const ALPHA_PACK: &str = "Alpha Pack";

/// What the snackbar showed before the panel opens: an error twice over, a
/// success and a host event.
pub fn snackbars() -> [(SnackbarKind, &'static str); 4] {
    [
        (SnackbarKind::Error, "The modpack could not be found."),
        (SnackbarKind::Success, "The modpack has been applied"),
        (SnackbarKind::Error, "The modpack could not be found."),
        (SnackbarKind::Neutral, "Every mod is up to date."),
    ]
}

/// Account notifications as the host pushes them: a plain unread one, an
/// invite, and one already read. Nothing is asked of Quadrant ID.
pub fn notifications() -> Vec<Notification> {
    let notification = |id: &str, kind: &str, message: String, at: i64, read: bool| Notification {
        notification_id: id.into(),
        user_id: "preview".into(),
        notification_type: Some(kind.into()),
        resource_id: None,
        message,
        created_at: String::new(),
        created_at_unix: at,
        read,
    };
    vec![
        notification(
            "plain",
            "generic",
            serde_json::json!({ "simple_message": "Gamma Pack was shared with you" }).to_string(),
            3,
            false,
        ),
        notification(
            "invite",
            "invite_to_sync",
            serde_json::json!({
                "notification_type": "invite_to_sync",
                "message": "You have been invited to collaborate on a modpack by sam",
                "invite_id": "cloud-gamma",
            })
            .to_string(),
            2,
            false,
        ),
        notification("old", "generic", "Welcome to Quadrant Sync".into(), 1, true),
    ]
}

/// Files of a modpack that no provider lets Quadrant download.
pub fn missing_files() -> Vec<MissingFile> {
    let file = |name: &str, file_name: &str, page: Option<&str>| MissingFile {
        key: name.into(),
        name: name.into(),
        file_name: file_name.into(),
        page: page.map(str::to_string),
        size: 1,
        sha1: Some("0".repeat(40)),
        mod_type: ModType::Mod,
        is_optional: false,
        folder: Some("mods".into()),
    };
    let page = Some("https://www.curseforge.com/minecraft/mc-mods");
    vec![
        file("Gravestones", "gravestones-1.21.1-4.2.jar", page),
        file("Better Torches", "bettertorches-2.0.jar", page),
        file("own-tweaks.jar", "own-tweaks.jar", None),
    ]
}

/// A news post nobody has read. The blog is not asked.
pub fn news() -> Vec<Article> {
    vec![Article {
        title: "Quadrant 26.10".into(),
        link: "https://blog.mrquantumoff.dev/".into(),
        summary: "<p>Faster mod search, <b>Prism Launcher</b> instances &amp; more.</p>".into(),
        date: chrono::DateTime::UNIX_EPOCH,
        guid: "preview".into(),
        new: true,
    }]
}

/// An account for the signed-in pictures. Nothing is asked of Quadrant ID.
pub fn account() -> AccountInfo {
    AccountInfo {
        id: "preview".into(),
        name: "Alex".into(),
        email: "alex@example.com".into(),
        quadrant_sync_limit: 10,
        quadrant_share_limit: 50,
        login: "alex".into(),
        notifications: Vec::new(),
        can_upload_mods: false,
        features: Vec::new(),
    }
}

/// Quadrant Sync records for the signed-in pictures: one paired with the
/// sandbox's Alpha Pack by name, one only in the cloud.
pub fn synced() -> Vec<SyncedModpack> {
    let owners = vec![
        ModpackOwner {
            username: "alex".into(),
            admin: true,
        },
        ModpackOwner {
            username: "sam".into(),
            admin: false,
        },
    ];
    let pack = |name: &str, id: &str, version: &str, loader, last_synced| {
        SyncedModpack {
        name: name.into(),
        minecraft_version: version.into(),
        mod_loader: loader,
        mods: r#"[{"id":"sodium","name":"sodium","source":"ModSource.modRinth","downloadUrl":"https://cdn.modrinth.com/data/fixture/sodium.jar"}]"#.into(),
        owners: owners.clone(),
        last_synced,
        modpack_id: id.into(),
    }
    };
    vec![
        pack(
            ALPHA_PACK,
            "cloud-alpha",
            "1.21.1",
            ModLoader::Fabric,
            1_789_830_660,
        ),
        pack(
            "Gamma Pack",
            "cloud-gamma",
            "1.20.4",
            ModLoader::NeoForge,
            1_789_000_000,
        ),
    ]
}

/// A cloud pack with an Online mod and files without a hash, so it shows both
/// warnings.
pub fn risky_synced() -> SyncedModpack {
    let mut pack = synced().remove(1);
    pack.mods = r#"[{"id":"fixture-sodium","name":"Sodium","source":"ModSource.modRinth","downloadUrl":"https://cdn.modrinth.com/data/fixture/sodium.jar","sha512":"00"},{"id":"fixture-lithium","name":"Lithium","source":"ModSource.modRinth","downloadUrl":"https://cdn.modrinth.com/data/fixture/lithium.jar"},{"id":"fixture-iris","name":"Iris Shaders","source":"ModSource.modRinth","downloadUrl":"https://cdn.modrinth.com/data/fixture/iris.jar"},{"id":"fixture-linked","name":"Linked Mod","source":"ModSource.online","downloadUrl":"https://files.example.com/linked.jar"}]"#.into();
    pack
}

/// A cloud pack with a mod, two resource packs, one of which is from a link, and
/// a shader.
pub fn synced_with_packs() -> SyncedModpack {
    let mut pack = synced().remove(1);
    let entry = |id: &str, name: &str, kind: &str, source: &str, url: &str| {
        serde_json::json!({
            "id": id, "name": name, "modType": kind, "source": source, "downloadUrl": url,
            "sha512": "00",
        })
    };
    let modrinth = "ModSource.modRinth";
    let mods = serde_json::json!([
        entry(
            "Q1vvjJYV",
            "BSL Shaders",
            "ShaderPack",
            modrinth,
            "https://cdn.modrinth.com/data/Q1vvjJYV/versions/WngcIzt8/BSLOriginal_v8.3.zip"
        ),
        entry(
            "Look from a link",
            "Look from a link",
            "ResourcePack",
            "ModSource.online",
            "https://files.example.com/look.zip"
        ),
        entry(
            "50dA9Sha",
            "Fresh Animations",
            "ResourcePack",
            modrinth,
            "https://cdn.modrinth.com/data/50dA9Sha/versions/EuGq94MY/FreshAnimations_v1.9.1.zip"
        ),
        entry(
            "AANobbMI",
            "Sodium",
            "Mod",
            modrinth,
            "https://cdn.modrinth.com/data/AANobbMI/versions/89KWO2YP/sodium.jar"
        ),
    ]);
    pack.mods = mods.to_string();
    pack
}

/// The applied modpack of `scripts/store-screenshots.sh`.
pub const STORE_PACK: &str = "Optimized 26.4";
/// The one most of the published pictures are about.
pub const STORE_FRIENDS_PACK: &str = "Create and Friends";

/// Friends of whom one plays [`STORE_FRIENDS_PACK`].
pub fn store_friends() -> Friends {
    let at = "2026-12-24T18:00:00Z";
    let person = |username: &str, name: &str| serde_json::json!({ "username": username, "display_name": name });
    serde_json::from_value(serde_json::json!({
        "limit": 200,
        "friends": [
            { "id": "f-sam", "person": person("sam", "Sam"), "since": at, "playing": {
                "session_id": "s-sam", "world_name": "Cogs by the sea",
                "minecraft_version": "1.21.1", "loader": "NeoForge",
                "pack_name": STORE_FRIENDS_PACK, "mod_count": 14,
            } },
            { "id": "f-dana", "person": person("dana", "Dana"), "since": at },
            { "id": "f-olena", "person": person("olena", "Olena"), "since": at },
            { "id": "f-deniz", "person": person("deniz", "Deniz"), "since": at },
        ],
        "incoming": [{ "id": "r-ada", "person": person("ada", "Ada"), "created_at": at }],
        "outgoing": [],
        "blocked": [],
    }))
    .expect("the friends of the published pictures")
}

/// The cloud copies of the sandbox's synced modpacks.
pub fn store_synced() -> Vec<SyncedModpack> {
    let mut synced = synced();
    for (pack, (name, version, mod_loader, last_synced)) in synced.iter_mut().zip([
        (STORE_PACK, "26.4", ModLoader::Fabric, 1_797_867_840),
        (
            STORE_FRIENDS_PACK,
            "1.21.1",
            ModLoader::NeoForge,
            1_797_612_900,
        ),
    ]) {
        pack.name = name.into();
        pack.minecraft_version = version.into();
        pack.last_synced = last_synced;
        pack.mod_loader = mod_loader;
    }
    synced
}
