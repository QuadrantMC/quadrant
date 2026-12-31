//! What `mmc-pack.json` may say: the components Prism installs Minecraft and
//! the loaders from, and how they change when a modpack is applied.

use crate::{
    Result,
    error::ErrorCode,
    http::Api,
    models::{ModLoader, stated_version},
};
use chrono::{DateTime, FixedOffset};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) const MINECRAFT_UID: &str = "net.minecraft";

/// The only `mmc-pack.json` layout Prism itself accepts. Quadrant never writes
/// this field, it only refuses to touch a manifest that does not declare it.
const PACK_FORMAT_VERSION: i64 = 1;

/// The Prism component uid for every loader Prism can install. A loader that is
/// not in this table has no Prism component, and its components are left alone.
const LOADER_COMPONENTS: &[(ModLoader, &str)] = &[
    (ModLoader::Fabric, "net.fabricmc.fabric-loader"),
    (ModLoader::Quilt, "org.quiltmc.quilt-loader"),
    (ModLoader::Forge, "net.minecraftforge"),
    (ModLoader::NeoForge, "net.neoforged"),
];

/// Mapping components that belong to the Fabric loader family rather than to
/// the instance, so they have to go when the instance leaves that family.
const FABRIC_FAMILY_MAPPINGS: &[&str] = &["net.fabricmc.intermediary", "org.quiltmc.hashed"];

/// What applying a modpack would change about an instance's components.
///
/// Every field is what the change would be, not whether there is one, so a
/// caller can show the move it is about to make.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SyncPlan {
    /// The Minecraft version the components will be rewritten to, if any.
    pub minecraft_version: Option<String>,
    /// The loader whose component will be added, swapped in or re-versioned.
    pub mod_loader: Option<ModLoader>,
    /// Whether applying needs a resolved loader build to go through, so a
    /// caller only reaches the network when the answer is used.
    pub needs_loader_version: bool,
}

/// The Prism component uid for `loader`, if Prism installs that loader.
pub(crate) fn loader_component_uid(loader: ModLoader) -> Option<&'static str> {
    LOADER_COMPONENTS
        .iter()
        .find(|(candidate, _)| *candidate == loader)
        .map(|(_, uid)| *uid)
}

pub(super) fn loader_for_component_uid(uid: &str) -> Option<ModLoader> {
    LOADER_COMPONENTS
        .iter()
        .find(|(_, candidate)| *candidate == uid)
        .map(|(loader, _)| *loader)
}

/// What the game of an instance consists of.
#[cfg(feature = "launcher")]
pub(crate) struct Parts {
    /// The loader and its version.
    pub loader: Option<(ModLoader, Option<String>)>,
    /// Whether there is anything besides Minecraft, the loader and what these
    /// need, such as a jar mod.
    pub has_others: bool,
}

#[cfg(feature = "launcher")]
impl Parts {
    /// Prism keeps a component that is switched off, which then is no part.
    pub fn of(pack: &Value) -> Result<Self> {
        let mut parts = Self {
            loader: None,
            has_others: false,
        };
        let components = validated_components(pack)?.iter();
        for component in components.filter(|component| component["disabled"] != true) {
            let uid = component["uid"].as_str().unwrap_or_default();
            let is_needed = component["dependencyOnly"] == true
                || FABRIC_FAMILY_MAPPINGS.contains(&uid)
                || [MINECRAFT_UID, "org.lwjgl", "org.lwjgl3"].contains(&uid);
            match loader_for_component_uid(uid) {
                Some(loader) if parts.loader.is_none() => {
                    let version = component["version"].as_str().map(ToOwned::to_owned);
                    parts.loader = Some((loader, version));
                }
                _ => parts.has_others |= !is_needed,
            }
        }
        Ok(parts)
    }
}

/// The manifest of an instance with this game. `loader` is the uid of its
/// component and its version. Prism finds out itself what these need.
#[cfg(feature = "launcher")]
pub(crate) fn new_pack(minecraft_version: &str, loader: Option<(&str, &str)>) -> Value {
    let minecraft = json!({
        "uid": MINECRAFT_UID,
        "version": minecraft_version,
        "important": true,
    });
    let loader = loader.map(|(uid, version)| json!({"uid": uid, "version": version}));
    let components: Vec<_> = std::iter::once(minecraft).chain(loader).collect();
    json!({"formatVersion": PACK_FORMAT_VERSION, "components": components})
}

/// The components of a manifest Quadrant may touch. `formatVersion` is Prism's
/// own compatibility gate, so a manifest that does not declare the version
/// Prism accepts is left untouched rather than rewritten blind.
pub(super) fn validated_components(pack: &Value) -> Result<&Vec<Value>> {
    if pack["formatVersion"].as_i64() != Some(PACK_FORMAT_VERSION) {
        return Err(anyhow::Error::from(ErrorCode::PrismInstanceUnreadable));
    }
    pack["components"]
        .as_array()
        .ok_or_else(|| anyhow::Error::from(ErrorCode::PrismInstanceUnreadable))
}

fn components_mut(pack: &mut Value) -> Result<&mut Vec<Value>> {
    validated_components(pack)?;
    pack.as_object_mut()
        .and_then(|object| object.get_mut("components"))
        .and_then(Value::as_array_mut)
        .ok_or_else(|| anyhow::Error::from(ErrorCode::PrismInstanceUnreadable))
}

/// Drops the `cached*` fields Prism fills in, so it re-resolves them for the
/// version that was just written instead of showing the previous one.
fn drop_cached_fields(component: &mut Value) {
    if let Some(object) = component.as_object_mut() {
        object.retain(|key, _| !key.starts_with("cached"));
    }
}

/// Whether Forge-family loader builds must be re-resolved for a new Minecraft
/// version. Fabric and Quilt loader builds are Minecraft-version independent.
fn loader_is_minecraft_specific(loader: ModLoader) -> bool {
    matches!(loader, ModLoader::Forge | ModLoader::NeoForge)
}

/// Whether a component holds mappings Prism pulls in for the Fabric loader
/// family rather than for the instance itself.
fn is_fabric_family_mapping(component: &Value) -> bool {
    component["dependencyOnly"] == true
        && component["uid"]
            .as_str()
            .is_some_and(|uid| FABRIC_FAMILY_MAPPINGS.contains(&uid))
}

/// Works out what applying a modpack would do to `pack`, without touching it.
///
/// The single reading of the sync rules: `sync_components` applies this plan
/// rather than deciding again.
pub fn plan_sync(pack: &Value, minecraft_version: &str, loader: ModLoader) -> Result<SyncPlan> {
    if stated_version(minecraft_version).is_none() {
        return Ok(SyncPlan::default());
    }
    let components = validated_components(pack)?;
    let rewrites_minecraft = components
        .iter()
        .find(|component| component["uid"] == MINECRAFT_UID)
        .is_none_or(|component| component["version"] != minecraft_version);

    let mut plan = SyncPlan {
        minecraft_version: rewrites_minecraft.then(|| minecraft_version.to_string()),
        ..SyncPlan::default()
    };

    if let Some(uid) = loader_component_uid(loader) {
        let installed = components.iter().any(|component| component["uid"] == uid);
        let other_loaders = components.iter().any(|component| {
            component["uid"].as_str().is_some_and(|existing| {
                existing != uid && loader_for_component_uid(existing).is_some()
            })
        });
        plan.needs_loader_version =
            !installed || (loader_is_minecraft_specific(loader) && rewrites_minecraft);
        plan.mod_loader = (plan.needs_loader_version || other_loaders).then_some(loader);
    }
    Ok(plan)
}

/// Aligns an instance's components with a modpack's Minecraft version and mod
/// loader, reporting whether anything changed.
///
/// The manifest is edited as raw JSON so fields Quadrant does not model survive
/// the rewrite. Returning `false` means the caller must not write the file, and
/// an error can leave `pack` partly edited, so it must be discarded.
pub(super) fn sync_components(
    pack: &mut Value,
    minecraft_version: &str,
    loader: ModLoader,
    loader_version: Option<&str>,
) -> Result<bool> {
    if stated_version(minecraft_version).is_none() {
        return Ok(false);
    }
    let plan = plan_sync(pack, minecraft_version, loader)?;
    let minecraft_changed = plan.minecraft_version.is_some();
    let components = components_mut(pack)?;
    let mut changed = minecraft_changed;

    match components
        .iter()
        .position(|component| component["uid"] == MINECRAFT_UID)
    {
        Some(index) => {
            let component = &mut components[index];
            if let Some(version) = plan.minecraft_version {
                component["version"] = Value::String(version);
                drop_cached_fields(component);
            }
            // Without `important` Prism lets the user remove Minecraft from the
            // instance, and skips its own re-resolve when the version changes.
            if component["important"] != true {
                component["important"] = Value::Bool(true);
                changed = true;
            }
        }
        None => components.push(json!({
            "uid": MINECRAFT_UID,
            "version": minecraft_version,
            "important": true,
        })),
    }

    if let Some(uid) = loader_component_uid(loader) {
        let before = components.len();
        components.retain(|component| {
            component["uid"].as_str().is_none_or(|existing| {
                existing == uid || loader_for_component_uid(existing).is_none()
            })
        });
        let mut loader_components_changed = components.len() != before;

        let rebuild = loader_is_minecraft_specific(loader) && minecraft_changed;
        match components
            .iter()
            .position(|component| component["uid"] == uid)
        {
            Some(index) if rebuild => {
                let version = loader_version.ok_or(ErrorCode::PrismLoaderVersionRequired)?;
                if components[index]["version"] != version {
                    components[index]["version"] = Value::String(version.to_string());
                    drop_cached_fields(&mut components[index]);
                    changed = true;
                }
            }
            Some(_) => {}
            None => {
                let version = loader_version.ok_or(ErrorCode::PrismLoaderVersionRequired)?;
                components.push(json!({ "uid": uid, "version": version }));
                loader_components_changed = true;
            }
        }

        // The mappings left over from a swapped-out Fabric or Quilt loader name
        // that family's intermediary, which an instance that no longer has the
        // family cannot launch with.
        if loader_components_changed && !matches!(loader, ModLoader::Fabric | ModLoader::Quilt) {
            components.retain(|component| !is_fabric_family_mapping(component));
        }
        changed |= loader_components_changed;
    }

    if minecraft_changed {
        // LWJGL and the intermediary mappings are pinned to what Prism resolved
        // for the previous Minecraft version, so dropping them makes Prism
        // re-resolve on the next launch. A new Minecraft version has to be
        // downloaded online anyway, whereas a loader-only change leaves them in
        // place so an already cached instance still launches offline.
        components.retain(|component| component["dependencyOnly"] != true);
        // Whatever is left cached its name and version for the Minecraft
        // version the instance is leaving.
        for component in components.iter_mut() {
            drop_cached_fields(component);
        }
    }
    Ok(changed)
}

/// Where Prism itself looks up which loader builds there are.
const META: Api = Api {
    base: "https://meta.prismlauncher.org",
    test_base: "QUADRANT_TEST_PRISM_META_BASE",
    key: None,
};

#[derive(Deserialize)]
struct MetaIndex {
    #[serde(default)]
    versions: Vec<MetaVersion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetaVersion {
    version: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    recommended: bool,
    #[serde(default)]
    release_time: String,
    #[serde(default)]
    requires: Vec<MetaRequirement>,
}

impl MetaVersion {
    fn released_at(&self) -> Option<DateTime<FixedOffset>> {
        DateTime::parse_from_rfc3339(&self.release_time).ok()
    }

    fn supports(&self, minecraft_version: &str) -> bool {
        self.requires
            .iter()
            .filter(|requirement| requirement.uid == MINECRAFT_UID)
            .all(|requirement| requirement.equals.as_deref() == Some(minecraft_version))
    }
}

#[derive(Deserialize)]
struct MetaRequirement {
    uid: String,
    #[serde(default)]
    equals: Option<String>,
}

/// The builds of a loader that Prism can install.
pub(crate) struct LoaderIndex(MetaIndex);

impl LoaderIndex {
    pub async fn fetch(loader: ModLoader) -> Result<Self> {
        let uid = loader_component_uid(loader).ok_or(ErrorCode::PrismLoaderVersionNotFound)?;
        Ok(Self(META.get(&format!("/v1/{uid}/index.json"), &[]).await?))
    }

    #[cfg(feature = "launcher")]
    pub fn has(&self, version: &str) -> bool {
        self.0.versions.iter().any(|each| each.version == version)
    }

    /// The newest build for this Minecraft version, or the newest that upstream
    /// marks as recommended if `recommended` and there is one. A beta only if
    /// there is nothing else.
    pub fn newest(&self, minecraft_version: &str, recommended: bool) -> Result<String> {
        let mut candidates: Vec<&MetaVersion> = self
            .0
            .versions
            .iter()
            .filter(|version| version.supports(minecraft_version))
            .collect();
        if recommended && candidates.iter().any(|version| version.recommended) {
            candidates.retain(|version| version.recommended);
        }
        if candidates.iter().any(|version| version.kind != "beta") {
            candidates.retain(|version| version.kind != "beta");
        }
        let newest = candidates
            .into_iter()
            .max_by_key(|version| version.released_at())
            .ok_or(ErrorCode::PrismLoaderVersionNotFound)?;
        Ok(newest.version.clone())
    }
}

/// Looks up the loader build Prism should use for a Minecraft version.
///
/// Prefers the newest build upstream marks as recommended, falling back to the
/// newest compatible build of any kind.
pub(super) async fn resolve_loader_version(
    loader: ModLoader,
    minecraft_version: &str,
) -> Result<String> {
    let index = LoaderIndex::fetch(loader).await?;
    index.newest(minecraft_version, true)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{error::user_facing, test_support::ProviderServer};
    use httpmock::Method::GET;

    pub(crate) fn pack_with(components: Value) -> Value {
        json!({ "formatVersion": 1, "components": components })
    }

    pub(crate) fn uids(pack: &Value) -> Vec<String> {
        pack["components"]
            .as_array()
            .unwrap()
            .iter()
            .map(|component| component["uid"].as_str().unwrap().to_string())
            .collect()
    }

    pub(crate) fn component<'a>(pack: &'a Value, uid: &str) -> &'a Value {
        pack["components"]
            .as_array()
            .unwrap()
            .iter()
            .find(|component| component["uid"] == uid)
            .unwrap_or_else(|| panic!("{uid} should be present"))
    }

    #[test]
    fn sync_components_updates_minecraft_and_clears_derived_state() {
        let mut pack = pack_with(json!([
            {
                "uid": MINECRAFT_UID,
                "version": "1.20.1",
                "important": true,
                "cachedName": "Minecraft",
                "cachedVersion": "1.20.1"
            },
            { "uid": "org.lwjgl3", "version": "3.3.2", "dependencyOnly": true },
            { "uid": "net.fabricmc.intermediary", "version": "1.20.1", "dependencyOnly": true }
        ]));

        assert!(sync_components(&mut pack, "1.21.1", ModLoader::Unknown, None).unwrap());

        assert_eq!(uids(&pack), [MINECRAFT_UID]);
        let minecraft = component(&pack, MINECRAFT_UID);
        assert_eq!(minecraft["version"], "1.21.1");
        assert_eq!(minecraft["important"], true);
        assert!(minecraft.get("cachedName").is_none());
        assert!(minecraft.get("cachedVersion").is_none());
    }

    #[test]
    fn sync_components_keeps_lwjgl_when_only_the_loader_changes() {
        let mut pack = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.21.1", "important": true },
            { "uid": "org.lwjgl3", "version": "3.3.3", "dependencyOnly": true },
            { "uid": "net.fabricmc.intermediary", "version": "1.21.1", "dependencyOnly": true },
            { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
        ]));

        assert!(
            sync_components(&mut pack, "1.21.1", ModLoader::NeoForge, Some("21.1.251")).unwrap()
        );

        // LWJGL stays so an already downloaded instance still launches offline,
        // while the Fabric mappings go with the Fabric loader.
        assert_eq!(uids(&pack), [MINECRAFT_UID, "org.lwjgl3", "net.neoforged"]);
        assert!(
            !sync_components(&mut pack, "1.21.1", ModLoader::NeoForge, Some("21.1.251")).unwrap()
        );
    }

    #[test]
    fn sync_components_keeps_the_mappings_shared_by_fabric_and_quilt() {
        let mut pack = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.21.1", "important": true },
            { "uid": "net.fabricmc.intermediary", "version": "1.21.1", "dependencyOnly": true },
            { "uid": "org.quiltmc.hashed", "version": "1.21.1", "dependencyOnly": true },
            { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
        ]));

        assert!(sync_components(&mut pack, "1.21.1", ModLoader::Quilt, Some("0.27.0")).unwrap());

        assert_eq!(
            uids(&pack),
            [
                MINECRAFT_UID,
                "net.fabricmc.intermediary",
                "org.quiltmc.hashed",
                "org.quiltmc.quilt-loader"
            ]
        );
    }

    #[test]
    fn sync_components_clears_cached_state_on_every_component() {
        let mut pack = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1", "important": true },
            {
                "uid": "net.fabricmc.fabric-loader",
                "version": "0.16.9",
                "cachedName": "Fabric Loader",
                "cachedRequires": [],
                "disabled": true
            }
        ]));

        assert!(sync_components(&mut pack, "1.21.1", ModLoader::Fabric, None).unwrap());

        let fabric = component(&pack, "net.fabricmc.fabric-loader");
        assert_eq!(fabric["version"], "0.16.9");
        assert!(fabric.get("cachedName").is_none());
        assert!(fabric.get("cachedRequires").is_none());
        // Fields Quadrant does not model are not cached state.
        assert_eq!(fabric["disabled"], true);
    }

    #[test]
    fn sync_components_restores_the_important_flag_on_minecraft() {
        let mut pack = pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.21.1" }]));

        assert!(sync_components(&mut pack, "1.21.1", ModLoader::Unknown, None).unwrap());
        assert_eq!(component(&pack, MINECRAFT_UID)["important"], true);
        assert!(!sync_components(&mut pack, "1.21.1", ModLoader::Unknown, None).unwrap());
    }

    #[test]
    fn sync_components_refuses_manifests_prism_would_not_accept() {
        for pack in [
            json!({ "components": [] }),
            json!({ "formatVersion": 2, "components": [] }),
            json!({ "formatVersion": "1", "components": [] }),
            json!({ "formatVersion": 1, "components": {} }),
            json!({ "formatVersion": 1 }),
            json!([]),
        ] {
            let mut pack = pack;
            let before = pack.clone();
            assert!(
                sync_components(&mut pack, "1.21.1", ModLoader::Fabric, Some("0.16.9"))
                    .unwrap_err()
                    .to_string()
                    .contains("errorPrismInstanceUnreadable"),
                "{before}"
            );
            assert_eq!(pack, before);
        }
    }

    #[test]
    fn sync_components_keeps_fabric_across_a_minecraft_change() {
        let mut pack = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1" },
            { "uid": "net.fabricmc.fabric-loader", "version": "0.15.0" }
        ]));

        assert!(sync_components(&mut pack, "1.21.1", ModLoader::Fabric, None).unwrap());

        assert_eq!(
            component(&pack, "net.fabricmc.fabric-loader")["version"],
            "0.15.0"
        );
        assert_eq!(component(&pack, MINECRAFT_UID)["version"], "1.21.1");
    }

    #[test]
    fn sync_components_reversions_forge_when_minecraft_changes() {
        let mut pack = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1" },
            { "uid": "net.minecraftforge", "version": "47.2.0", "cachedName": "Forge" }
        ]));

        assert!(
            sync_components(&mut pack, "1.21.1", ModLoader::Forge, None)
                .unwrap_err()
                .to_string()
                .contains("errorPrismLoaderVersionRequired")
        );

        let mut pack = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1" },
            { "uid": "net.minecraftforge", "version": "47.2.0", "cachedName": "Forge" }
        ]));
        assert!(sync_components(&mut pack, "1.21.1", ModLoader::Forge, Some("52.0.2")).unwrap());
        let forge = component(&pack, "net.minecraftforge");
        assert_eq!(forge["version"], "52.0.2");
        assert!(forge.get("cachedName").is_none());
    }

    #[test]
    fn sync_components_keeps_forge_version_when_minecraft_is_unchanged() {
        let mut pack = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1", "important": true },
            { "uid": "net.minecraftforge", "version": "47.2.0" }
        ]));

        assert!(!sync_components(&mut pack, "1.20.1", ModLoader::Forge, None).unwrap());
        assert_eq!(component(&pack, "net.minecraftforge")["version"], "47.2.0");
    }

    #[test]
    fn sync_components_swaps_the_loader() {
        let mut pack = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.21.1" },
            { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
        ]));

        assert!(
            sync_components(&mut pack, "1.21.1", ModLoader::NeoForge, Some("21.1.80")).unwrap()
        );

        assert_eq!(uids(&pack), [MINECRAFT_UID, "net.neoforged"]);
        assert_eq!(component(&pack, "net.neoforged")["version"], "21.1.80");
    }

    #[test]
    fn sync_components_leaves_loaders_prism_does_not_know() {
        for loader in [ModLoader::Unknown, ModLoader::Babric, ModLoader::Rift] {
            let mut pack = pack_with(json!([
                { "uid": MINECRAFT_UID, "version": "1.21.1", "important": true },
                { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
            ]));

            assert!(!sync_components(&mut pack, "1.21.1", loader, None).unwrap());
            assert_eq!(uids(&pack), [MINECRAFT_UID, "net.fabricmc.fabric-loader"]);
        }
    }

    #[test]
    fn sync_components_skips_packs_without_a_manifest_version() {
        for version in ["", "-"] {
            let mut pack = pack_with(json!([{ "uid": MINECRAFT_UID, "version": "1.20.1" }]));
            assert!(!sync_components(&mut pack, version, ModLoader::Forge, None).unwrap());
            assert_eq!(component(&pack, MINECRAFT_UID)["version"], "1.20.1");
        }
    }

    #[test]
    fn sync_components_is_idempotent_and_preserves_unknown_fields() {
        let mut pack = json!({
            "formatVersion": 1,
            "quadrantUnknown": { "keep": true },
            "components": [
                { "uid": MINECRAFT_UID, "version": "1.20.1" },
                { "uid": "org.lwjgl3", "version": "3.3.2", "dependencyOnly": true }
            ]
        });

        assert!(sync_components(&mut pack, "1.21.1", ModLoader::Fabric, Some("0.16.9")).unwrap());
        let after_first = pack.clone();
        assert!(!sync_components(&mut pack, "1.21.1", ModLoader::Fabric, Some("0.16.9")).unwrap());

        assert_eq!(pack, after_first);
        assert_eq!(pack["quadrantUnknown"]["keep"], true);
        assert_eq!(pack["formatVersion"], 1);
        assert_eq!(uids(&pack), [MINECRAFT_UID, "net.fabricmc.fabric-loader"]);
    }

    #[test]
    fn sync_components_adds_a_missing_minecraft_component() {
        let mut pack = pack_with(json!([]));
        assert!(sync_components(&mut pack, "1.21.1", ModLoader::Unknown, None).unwrap());
        let minecraft = component(&pack, MINECRAFT_UID);
        assert_eq!(minecraft["version"], "1.21.1");
        assert_eq!(minecraft["important"], true);
    }

    #[test]
    fn plan_sync_reports_the_move_each_target_would_make() {
        let forge = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1" },
            { "uid": "net.minecraftforge", "version": "47.2.0" }
        ]));
        let fabric = pack_with(json!([
            { "uid": MINECRAFT_UID, "version": "1.20.1" },
            { "uid": "net.fabricmc.fabric-loader", "version": "0.15.0" }
        ]));

        for (pack, version, loader, expected) in [
            // Nothing to do: the instance already runs what the modpack wants.
            (&forge, "1.20.1", ModLoader::Forge, SyncPlan::default()),
            // A Forge build is pinned to the Minecraft version, so moving the
            // version re-versions the loader too.
            (
                &forge,
                "1.21.1",
                ModLoader::Forge,
                SyncPlan {
                    minecraft_version: Some("1.21.1".to_string()),
                    mod_loader: Some(ModLoader::Forge),
                    needs_loader_version: true,
                },
            ),
            // A swap needs a build for a loader the instance does not have.
            (
                &forge,
                "1.20.1",
                ModLoader::Fabric,
                SyncPlan {
                    minecraft_version: None,
                    mod_loader: Some(ModLoader::Fabric),
                    needs_loader_version: true,
                },
            ),
            // Fabric builds are Minecraft-version independent, so the kept
            // loader component is not a change.
            (
                &fabric,
                "1.21.1",
                ModLoader::Fabric,
                SyncPlan {
                    minecraft_version: Some("1.21.1".to_string()),
                    mod_loader: None,
                    needs_loader_version: false,
                },
            ),
            // A loader Prism does not install leaves the loader components be.
            (
                &forge,
                "1.21.1",
                ModLoader::Unknown,
                SyncPlan {
                    minecraft_version: Some("1.21.1".to_string()),
                    mod_loader: None,
                    needs_loader_version: false,
                },
            ),
            // A modpack with no manifest version says nothing about the target.
            (&forge, "-", ModLoader::Fabric, SyncPlan::default()),
            (&forge, "", ModLoader::Fabric, SyncPlan::default()),
        ] {
            assert_eq!(
                plan_sync(pack, version, loader).unwrap(),
                expected,
                "{version} {loader:?}"
            );
        }

        assert_eq!(
            plan_sync(&pack_with(json!([])), "1.21.1", ModLoader::Fabric).unwrap(),
            SyncPlan {
                minecraft_version: Some("1.21.1".to_string()),
                mod_loader: Some(ModLoader::Fabric),
                needs_loader_version: true,
            }
        );
        assert!(
            plan_sync(&json!({ "components": [] }), "1.21.1", ModLoader::Fabric)
                .unwrap_err()
                .to_string()
                .contains("errorPrismInstanceUnreadable")
        );
    }

    #[tokio::test]
    async fn resolve_loader_version_prefers_the_newest_recommended_build() {
        let server = ProviderServer::start().await;
        let fabric = server.mock(|when, then| {
            when.method(GET).path("/v1/net.fabricmc.fabric-loader/index.json");
            then.status(200).json_body(json!({
                "versions": [
                    { "version": "0.15.0", "recommended": true, "releaseTime": "2024-01-01T00:00:00+00:00" },
                    { "version": "0.16.9", "recommended": true, "releaseTime": "2024-09-01T00:00:00+00:00" },
                    { "version": "0.17.0-beta", "recommended": false, "releaseTime": "2025-01-01T00:00:00+00:00" }
                ]
            }));
        });
        let forge = server.mock(|when, then| {
            when.method(GET).path("/v1/net.minecraftforge/index.json");
            then.status(200).json_body(json!({
                "versions": [
                    {
                        "version": "47.2.0",
                        "recommended": true,
                        "releaseTime": "2023-06-01T00:00:00+00:00",
                        "requires": [{ "uid": MINECRAFT_UID, "equals": "1.20.1" }]
                    },
                    {
                        "version": "47.4.0",
                        "recommended": false,
                        "releaseTime": "2024-06-01T00:00:00+00:00",
                        "requires": [{ "uid": MINECRAFT_UID, "equals": "1.20.1" }]
                    },
                    {
                        "version": "52.0.2",
                        "recommended": true,
                        "releaseTime": "2024-08-01T00:00:00+00:00",
                        "requires": [{ "uid": MINECRAFT_UID, "equals": "1.21.1" }]
                    }
                ]
            }));
        });
        // NeoForge marks nothing as recommended, and dates its builds with
        // fractional seconds and non-UTC offsets in an order that does not match
        // the array order.
        let neoforge = server.mock(|when, then| {
            when.method(GET).path("/v1/net.neoforged/index.json");
            then.status(200).json_body(json!({
                "versions": [
                    {
                        "version": "21.1.251",
                        "releaseTime": "2026-09-18T16:17:21.691325+00:00",
                        "requires": [{ "uid": MINECRAFT_UID, "equals": "1.21.1" }]
                    },
                    {
                        "version": "21.1.300",
                        "releaseTime": "2026-09-18T19:00:00+02:00",
                        "requires": [{ "uid": MINECRAFT_UID, "equals": "1.21.1" }]
                    },
                    {
                        "version": "21.1.999",
                        "releaseTime": "not a timestamp",
                        "requires": [{ "uid": MINECRAFT_UID, "equals": "1.21.1" }]
                    }
                ]
            }));
        });

        assert_eq!(
            resolve_loader_version(ModLoader::Fabric, "1.21.1")
                .await
                .unwrap(),
            "0.16.9"
        );
        // The recommended build for 1.20.1 wins over a newer unrecommended one.
        assert_eq!(
            resolve_loader_version(ModLoader::Forge, "1.20.1")
                .await
                .unwrap(),
            "47.2.0"
        );
        // 19:00+02:00 is 17:00 UTC, so it beats the 16:17 UTC build.
        assert_eq!(
            resolve_loader_version(ModLoader::NeoForge, "1.21.1")
                .await
                .unwrap(),
            "21.1.300"
        );
        assert!(
            resolve_loader_version(ModLoader::Forge, "1.7.10")
                .await
                .unwrap_err()
                .to_string()
                .contains("errorPrismLoaderVersionNotFound")
        );
        assert!(
            resolve_loader_version(ModLoader::Babric, "1.21.1")
                .await
                .unwrap_err()
                .to_string()
                .contains("errorPrismLoaderVersionNotFound")
        );

        fabric.assert_calls(1);
        forge.assert_calls(2);
        neoforge.assert_calls(1);
    }

    #[tokio::test]
    async fn the_loader_builds_out_of_reach_are_a_network_error() {
        let _server = ProviderServer::start().await;
        ProviderServer::answer_from("http://127.0.0.1:1");
        let looked_up = resolve_loader_version(ModLoader::Fabric, "1.21.1").await;
        assert_eq!(
            user_facing(looked_up.unwrap_err()).to_string(),
            "errorNetwork"
        );
    }
}
