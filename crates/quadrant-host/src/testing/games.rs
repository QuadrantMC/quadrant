//! A stand-in for Mojang's servers.

use httpmock::{Method::GET, MockServer};
use serde_json::json;
use sha1::{Digest as _, Sha1};

/// Serves a Minecraft 1.21.1 that is nothing but its arguments.
pub(crate) fn serve_version(server: &MockServer) {
    let has = |path: &str, body: String| {
        let file = json!({
            "id": "1", "url": server.url(path), "size": body.len(),
            "sha1": Sha1::digest(&body).iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
        });
        server.mock(|when, then| {
            when.method(GET).path(path);
            then.status(200).body(body);
        });
        file
    };
    let version = json!({
        "id": "1.21.1",
        "type": "release",
        "mainClass": "net.minecraft.client.main.Main",
        "arguments": {"game": ["--accessToken", "${auth_access_token}"], "jvm": []},
        "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21},
        "libraries": [],
        "assetIndex": has("/index.json", json!({"objects": {}}).to_string()),
        "downloads": {"client": has("/client.jar", "jar".to_string())},
    });
    let mut listed = has("/1.21.1.json", version.to_string());
    listed["id"] = json!("1.21.1");
    listed["type"] = json!("release");
    listed["releaseTime"] = json!("2024-08-08T12:24:45+00:00");
    let list = json!({
        "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
        "versions": [listed],
    });
    has("/version_manifest_v2.json", list.to_string());
}
