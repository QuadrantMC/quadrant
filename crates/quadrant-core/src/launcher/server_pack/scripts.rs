//! What starts a server, and what to know before that.

use super::ServerPlan;
use crate::launcher::loaders::ServerStart;

/// A text file of a server pack.
pub(super) struct Script {
    pub name: &'static str,
    pub text: String,
    pub is_program: bool,
}

pub(super) fn all(
    plan: &ServerPlan,
    start: &ServerStart,
    memory: u64,
    has_log: bool,
) -> [Script; 3] {
    let java = plan.java;
    let (unix, windows) = match start {
        ServerStart::Jar(jar) => (format!("-jar \"{jar}\""), format!("-jar \"{jar}\"")),
        ServerStart::Arguments { unix, windows } => {
            (format!("\"@{unix}\""), format!("\"@{windows}\""))
        }
    };
    let log = match has_log {
        true => format!(" -Dlog4j.configurationFile={LOG_CONFIG}"),
        false => String::new(),
    };
    let safe = format!("-Dlog4j2.formatMsgNoLookups=true{log}");
    let sh = format!(
        r#"#!/bin/sh
# The most memory the server may use, in megabytes.
MEMORY={memory}
# Java {java}. Put the path of another one here if "java" is not the right one.
JAVA="${{JAVA:-java}}"

cd "$(dirname "$0")" || exit 1
if ! command -v "$JAVA" > /dev/null; then
    echo "This server needs Java {java}. Install it, or set JAVA at the top of start.sh."
    exit 1
fi
exec "$JAVA" "-Xmx${{MEMORY}}M" {safe} {unix} nogui "$@"
"#
    );
    let bat = format!(
        r#"@echo off
rem The most memory the server may use, in megabytes.
set MEMORY={memory}
rem Java {java}. Put the path of another one here if "java" is not the right one.
if not defined JAVA set JAVA=java

cd /d "%~dp0"
"%JAVA%" -Xmx%MEMORY%M {safe} {windows} nogui %*
if errorlevel 1 echo The server ended with an error. It needs Java {java}.
pause
"#
    );
    [
        Script {
            name: "start.sh",
            text: sh,
            is_program: true,
        },
        Script {
            name: "start.bat",
            text: bat.replace('\n', "\r\n"),
            is_program: false,
        },
        Script {
            name: "README.txt",
            // Older Notepads want it like this, and nothing else minds.
            text: readme(plan, memory).replace('\n', "\r\n"),
            is_program: false,
        },
    ]
}

/// The log of Minecraft 1.16 and older can be made to run code by what a player
/// says. This is Mojang's own setting against it.
pub(super) const LOG_CONFIG: &str = "log4j2_112-116.xml";

fn readme(plan: &ServerPlan, memory: u64) -> String {
    let ServerPlan {
        modpack,
        minecraft_version: minecraft,
        mod_loader: loader,
        loader_version: version,
        java,
        ..
    } = plan;
    format!(
        r#"Server for {modpack}
Minecraft {minecraft}, {loader} {version}

1. Install Java {java}.
2. Start the server once: start.sh on Linux and macOS, start.bat on Windows.
   It makes the file eula.txt and stops.
3. Read Minecraft's EULA at https://aka.ms/MinecraftEULA. If you agree to it,
   change eula=false to eula=true in eula.txt.
4. Start the server again. Type "stop" to end it.

The server may use {memory} MB of memory. To change that, open start.sh or
start.bat and change MEMORY at the top.

Who plays on it needs the same modpack. The port is 25565 unless you change
server-port in server.properties. For friends to join from elsewhere, that port
has to be open in your router and firewall.

This folder has Minecraft's own server in it, which only Mojang may hand out.
Use it for your server, and don't publish it. Share the modpack instead.
"#
    )
}
