use std::{fs, io::Write as _, path::PathBuf};

use tempfile::TempDir;
use zip::{ZipWriter, write::SimpleFileOptions};

use super::*;
use crate::launcher::logs;

fn jar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut jar = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, contents) in files {
        jar.start_file(*name, SimpleFileOptions::default()).unwrap();
        jar.write_all(contents).unwrap();
    }
    jar.finish().unwrap().into_inner()
}

fn fabric(id: &str, name: &str, class: &str) -> Vec<u8> {
    let metadata = format!(r#"{{"id": "{id}", "name": "{name}", "version": "1"}}"#);
    jar(&[("fabric.mod.json", metadata.as_bytes()), (class, b"")])
}

/// A folder with Iris, Create, and a mod that brings a library.
fn mods() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    fs::create_dir(&mods).unwrap();
    let library = fabric("carpetlib", "Carpet Library", "carpet/lib/Roll.class");
    let carpet = jar(&[
        ("fabric.mod.json", br#"{"id": "carpet", "name": "Carpet"}"#),
        ("META-INF/jars/lib.jar", &library),
    ]);
    let create = jar(&[(
        "META-INF/mods.toml",
        b"[[mods]]\nmodId=\"create\"\ndisplayName=\"Create\"",
    )]);
    for (file, contents) in [
        (
            "iris-1.8.jar",
            fabric(
                "iris",
                "Iris Shaders",
                "net/irisshaders/iris/gl/GlShader.class",
            ),
        ),
        ("create-0.5.1.jar", create),
        ("carpet.jar", carpet),
        ("broken.jar", b"no jar".to_vec()),
        ("off.jar.disabled", fabric("off", "Off", "a/Off.class")),
    ] {
        fs::write(mods.join(file), contents).unwrap();
    }
    (dir, mods)
}

fn explained(report: Option<&str>, log: &str, mods: &Path) -> Explanation {
    let report = report.map(logs::lines);
    explain(report.as_deref(), &logs::lines(log), mods)
}

fn suspects(explained: &Explanation) -> Vec<(&str, Option<&str>, Evidence)> {
    let suspects = explained.suspects.iter();
    suspects
        .map(|one| (one.name.as_str(), one.file.as_deref(), one.evidence))
        .collect()
}

const REPORT: &str = "---- Minecraft Crash Report ----
// Why did you do that?

Time: 2026-12-31 12:04:10
Description: Rendering overlay

java.lang.IllegalStateException: Failed
\tat net.minecraft.class_310.method_1(class_310.java:1)
\tat carpet.lib.Roll.up(Roll.java:7)
Caused by: java.lang.RuntimeException: Failed to compile shader
\tat net.minecraft.class_757.method_2(class_757.java:2)
\tat net.irisshaders.iris.gl.GlShader.create(GlShader.java:58)
\tat com.nobody.knows.It.is(It.java:1)
\t... 12 more


A detailed walkthrough of the error, its code path and all known details is as follows:
\tat a.Off.on(Off.java:1)
";

#[test]
fn a_report_names_the_mods_of_its_trace_from_the_inside_out() {
    let (_dir, mods) = mods();
    let found = explained(Some(REPORT), "", &mods);
    assert_eq!(found.description.as_deref(), Some("Rendering overlay"));
    assert_eq!(
        found.exception.as_deref(),
        Some("java.lang.RuntimeException: Failed to compile shader")
    );
    // The library is Carpet's, since that is the jar the user knows.
    assert_eq!(
        suspects(&found),
        [
            ("Iris Shaders", Some("iris-1.8.jar"), Evidence::StackTrace),
            ("Carpet", Some("carpet.jar"), Evidence::StackTrace),
        ]
    );
    assert!(found.suspects[0].quote.contains("GlShader.java:58"));
    assert!(found.causes.is_empty());

    // The same out of the log, where the game prints it too.
    let log = format!("[12:00:00] [main/INFO]: a\n{REPORT}\n[12:05:00] [main/INFO]: b");
    assert_eq!(explained(None, &log, &mods), found);
    // A log that ends well has traces as well, and nobody to suspect.
    let log = "[12:00:00] [main/ERROR]: a\njava.lang.Error: b\n\tat net.irisshaders.iris.gl.GlShader.create(A.java:1)";
    assert!(explained(None, log, &mods).is_empty());
}

#[test]
fn what_forge_and_mixin_say_of_a_frame_names_its_mod() {
    let (_dir, mods) = mods();
    let named = |lines: &str| {
        let report = format!("---- Minecraft Crash Report ----\njava.lang.Error: a\n{lines}");
        let found = explained(Some(&report), "", &mods);
        let suspects = found.suspects.into_iter();
        suspects
            .map(|one| (one.id, one.evidence))
            .collect::<Vec<_>>()
    };
    let create = |evidence| vec![("create".to_string(), evidence)];
    for frame in [
        "\tat TRANSFORMER/create@0.5.1/com.simibubi.create.A.b(A.java:1) ~[?:?] {re:classloading}",
        "\tat com.simibubi.create.A.b(A.java:1) ~[create-0.5.1.jar%23200!/:0.5.1] {re:mixin}",
        "\tat net.minecraft.A.handler$zza000$create$onTick(A.java:1) ~[client.jar:?]",
    ] {
        assert_eq!(named(frame), create(Evidence::StackTrace), "{frame}");
    }
    let listed = "\n-- System Details --\nDetails:\n\tSuspected Mods: \n\t\tCreate (create), Version: 0.5.1\n\t\t\tat x\n\tOther: (iris)";
    assert_eq!(named(listed), create(Evidence::SuspectedByLoader));
    let line = "Suspected Mods: Create (create), Minecraft (minecraft)\n";
    assert_eq!(named(line), create(Evidence::SuspectedByLoader));
    assert!(named("Suspected Mods: NONE").is_empty());
    // A mod that the folder doesn't have can still be told of, without a file.
    let failed = "java.lang.Error: b\nCaused by: org.spongepowered.asm.mixin.MixinApplyError: Mixin [x.mixins.json:A from mod ghost] failed";
    let report = format!("---- Minecraft Crash Report ----\n{failed}");
    let found = explained(Some(&report), "", &mods);
    assert_eq!(suspects(&found), [("ghost", None, Evidence::FailedChange)]);
}

/// Everything found in `log`, as JSON without what it was read from.
fn causes(log: &str, mods: &Path) -> Vec<serde_json::Value> {
    let causes = explained(None, log, mods).causes.into_iter();
    causes
        .map(|cause| {
            let mut cause = serde_json::to_value(cause).unwrap();
            cause.as_object_mut().unwrap().remove("quote");
            cause
        })
        .collect()
}

#[test]
fn known_causes_are_recognised_and_come_with_a_next_step() {
    use serde_json::json;
    let (_dir, mods) = mods();
    let java = |needed: Option<u32>, used: Option<u32>| {
        json!({"kind": "wrongJava", "needed": needed, "used": used,
            "nextStep": {"kind": "changeJava", "major": needed}})
    };
    let driver = |library: Option<&str>| {
        json!({"kind": "graphicsDriver", "library": library,
            "nextStep": {"kind": "updateGraphicsDriver"}})
    };
    for (line, cause) in [
        (
            "java.lang.UnsupportedClassVersionError: a/B has been compiled by a more recent version of the Java Runtime (class file version 65.0), this version of the Java Runtime only recognizes class file versions up to 61.0",
            java(Some(21), Some(17)),
        ),
        (
            "java.lang.IllegalArgumentException: Unsupported class file major version 69",
            java(None, Some(25)),
        ),
        (
            "class jdk.internal.loader.ClassLoaders$AppClassLoader cannot be cast to class java.net.URLClassLoader",
            java(Some(8), None),
        ),
        (
            "\t - Mod 'Carpet' (carpet) 1.4 requires version 21 or later of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 17!",
            java(Some(21), Some(17)),
        ),
        (
            "Exception in thread \"a\" java.lang.OutOfMemoryError: Java heap space",
            json!({"kind": "outOfMemory", "nextStep": {"kind": "moreMemory"}}),
        ),
        (
            "# There is insufficient memory for the Java Runtime Environment to continue.",
            json!({"kind": "computerOutOfMemory", "nextStep": {"kind": "lessMemory"}}),
        ),
        (
            "org.lwjgl.LWJGLException: Pixel format not accelerated",
            driver(None),
        ),
        ("# C  [atio6axx.dll+0x1a2b3c]", driver(Some("atio6axx.dll"))),
        (
            "# C  [libnvidia-glcore.so.550.1+0x1]",
            driver(Some("libnvidia-glcore.so.550.1")),
        ),
        (
            "# C  [radeonsi_dri.so+0x1]",
            driver(Some("radeonsi_dri.so")),
        ),
    ] {
        assert_eq!(causes(line, &mods), [cause], "{line}");
    }
    for line in [
        "# C  [libc.so.6+0x1]",
        "# C  [lwjgl_opengl.dll+0x1]",
        "Mod foo requires a restart to work",
        "[12:00:00] [main/INFO]: Loading 3 mods",
    ] {
        assert!(causes(line, &mods).is_empty(), "{line}");
    }
}

#[test]
fn mods_that_need_others_are_told_in_every_loaders_words() {
    use serde_json::json;
    let (_dir, mods) = mods();
    let fabric = "Incompatible mods found!
\t - Mod 'Iris Shaders' (iris) 1.8 requires version 0.6 of mod 'Sodium' (sodium), which is missing!
\t - Mod 'Carpet' (carpet) 1.4 requires any version of fabric-api, which is missing!
\t - Mod 'Iris Shaders' (iris) 1.8 requires any version of fabric-api, which is missing!
\t - Mod 'Iris Shaders' (iris) 1.8 requires version 1.21.1 of 'Minecraft' (minecraft), but only the wrong version is present: 1.20.1!
\t - Mod 'Iris Shaders' (iris) 1.8 is incompatible with any version of mod 'Create' (create), but a matching version is present: 0.5.1!";
    assert_eq!(
        causes(fabric, &mods),
        [
            json!({"kind": "missingMod", "id": "sodium", "name": "Sodium", "neededBy": ["iris"],
                "wanted": "version 0.6", "nextStep": {"kind": "installMod", "id": "sodium"}}),
            json!({"kind": "missingMod", "id": "fabric-api", "name": "fabric-api",
                "neededBy": ["carpet", "iris"], "wanted": null,
                "nextStep": {"kind": "installMod", "id": "fabric-api"}}),
            json!({"kind": "wrongVersion", "id": "minecraft", "name": "Minecraft",
                "neededBy": ["iris"], "wanted": "version 1.21.1", "installed": "1.20.1",
                "nextStep": {"kind": "changeModVersion", "id": "iris", "file": "iris-1.8.jar"}}),
            json!({"kind": "incompatibleMods", "id": "iris", "name": "Iris Shaders",
                "with": "create",
                "nextStep": {"kind": "turnOffOne", "files": ["iris-1.8.jar", "create-0.5.1.jar"]}}),
        ]
    );

    let found = explained(None, fabric, &mods);
    assert_eq!(found.name_of("create"), "Create");
    assert_eq!(found.name_of("sodium"), "sodium");
    let geckolib = json!({"kind": "missingMod", "id": "geckolib", "name": "geckolib",
        "neededBy": ["create"], "wanted": "[4.2,)",
        "nextStep": {"kind": "installMod", "id": "geckolib"}});
    let forge = "\tMod ID: 'geckolib', Requested by: 'create', Expected range: '[4.2,)', Actual version: '[MISSING]'";
    assert_eq!(causes(forge, &mods), [geckolib]);
    let forge = "Mod §ecreate§r requires §6geckolib§r §o4.2 or above§r\n§7Currently, §6geckolib§r§7 is §o§nnot installed§r";
    let missing = &causes(forge, &mods)[0];
    assert_eq!(
        (&missing["kind"], &missing["wanted"]),
        (&json!("missingMod"), &json!("4.2 or above"))
    );
    let forge = "Mod create requires forge 47.3 or above\nCurrently, forge is 47.1.0";
    let loader = &causes(forge, &mods)[0];
    assert_eq!(loader["installed"], "47.1.0");
    assert_eq!(loader["nextStep"], json!({"kind": "changeLoaderVersion"}));
}

#[test]
fn a_mod_that_is_there_twice_is_a_cause() {
    let (_dir, mods) = mods();
    fs::write(
        mods.join("iris-1.7.jar"),
        fabric("iris", "Iris Shaders", "x"),
    )
    .unwrap();
    let found = explained(Some(REPORT), "", &mods);
    let files = vec!["iris-1.7.jar".to_string(), "iris-1.8.jar".to_string()];
    assert_eq!(found.causes[0].next_step, NextStep::TurnOffOne { files });
    // It needn't be suspected as well.
    assert_eq!(suspects(&found).len(), 1);
    let log = "[12:00:00] [main/ERROR]: Found duplicate mods:";
    assert_eq!(explained(None, log, &mods).causes, found.causes);
    // A loader that takes the newer one goes on.
    assert!(explained(None, "[12:00:00] [main/INFO]: a", &mods).is_empty());
}

/// Prints how long the longest log that is read takes, for whoever changes
/// this: `cargo test -p quadrant-core --features launcher longest -- --ignored --nocapture`.
#[test]
#[ignore = "only prints times"]
fn the_longest_log_is_read_and_explained() {
    let (dir, mods) = mods();
    let path = dir.path().join("a.log");
    let line =
        "[12:01:07] [Render thread/INFO]: Loaded 1024x512x4 minecraft:textures/atlas/blocks.png\n";
    let text = line.repeat(25 * 1024 * 1024 / line.len() - 100) + REPORT;
    fs::write(&path, text).unwrap();
    let begun = std::time::Instant::now();
    let lines = logs::read(&path).unwrap();
    println!("{} lines read in {:?}", lines.len(), begun.elapsed());
    let begun = std::time::Instant::now();
    assert!(!explain(None, &lines, &mods).is_empty());
    println!("explained in {:?}", begun.elapsed());
    let search = logs::Search::new("render", false);
    let begun = std::time::Instant::now();
    let found = lines.iter().filter(|line| search.passes(line)).count();
    println!("{found} lines found in {:?}", begun.elapsed());
}
