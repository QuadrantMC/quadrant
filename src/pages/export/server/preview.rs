//! What tests and screenshots show in the dialog, since a real plan asks Mojang
//! and the loader.

use quadrant_core::{
    export_parts::{ExportChoice, ExportPart},
    launcher::server_pack::ServerPlan,
};
use serde_json::json;

/// JourneyMap isn't said to be for anybody, Sodium is for players, and Create
/// needs Flywheel, which is for both.
pub fn plan() -> ServerPlan {
    let it = |name: &str, size: u64, verdict: &str, because: serde_json::Value| {
        json!({
            "name": name, "fileName": format!("{}.jar", name.to_lowercase()), "size": size,
            "verdict": verdict, "because": because, "lacks": [],
        })
    };
    let mut chat = it("Chat", 2_400_000, "runs", json!("jar"));
    chat["lacks"] = json!(["voice"]);
    let plan = json!({
        "modpack": "Alpha",
        "minecraftVersion": "1.21.1",
        "modLoader": "Fabric",
        "loaderVersion": "0.20.1",
        "java": 21,
        "mods": [
            chat,
            it("Flywheel", 1_100_000, "runs", json!({"mod": "Create"})),
            it("JourneyMap", 7_300_000, "nobodySays", json!(null)),
            it("Lithium", 700_000, "runs", json!({"site": "modrinth"})),
            it("Sodium", 1_300_000, "clientOnly", json!("jar")),
            it("Extra", 90_000, "clientOnly", json!({"mod": "Sodium"})),
        ],
        "missing": ["Gone"],
        "silent": ["curseforge"],
    });
    let mut plan: ServerPlan = serde_json::from_value(plan).expect("a plan");
    let parts = [
        (ExportPart::Config, 120_000),
        (ExportPart::World("Home".into()), 48_000_000),
    ];
    let parts = parts.map(|(part, bytes)| ExportChoice { part, bytes });
    plan.parts = parts.into();
    plan
}
