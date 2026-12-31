//! The graphics cards of a computer that has several, as laptops do, and how to
//! have a game drawn by the fast one.
//!
//! Only Linux is told by a program's environment. Windows keeps the choice by
//! the path of a program, and the Java that a game runs with is other games'
//! and programs' too. macOS sees to it by itself. So both list no cards.
//!
//! What a card takes is what switcheroo-control says, which desktops ask too.
//! Without it, it follows from what the kernel says of the cards.

use crate::models::{EnvVar, GraphicsCard};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    /// Whether programs get it that don't ask for another.
    pub is_default: bool,
    /// Whether it is the one that [`GraphicsCard::Fast`] means.
    pub is_fast: bool,
    /// What has a program use it.
    env: Vec<EnvVar>,
}

/// The cards there are to choose from. Fewer than two are no choice.
pub async fn list() -> Vec<Card> {
    #[cfg(target_os = "linux")]
    return linux::list().await;
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

/// Adds to `env`, which a game with Zink has some variables in already, what
/// `choice` takes.
pub async fn choose(choice: GraphicsCard, env: &mut Vec<EnvVar>) {
    if choice == GraphicsCard::Fast {
        add_fast(&list().await, env);
    }
}

fn add_fast(cards: &[Card], env: &mut Vec<EnvVar>) {
    let fast = cards.iter().find(|card| card.is_fast);
    let Some(fast) = fast.filter(|card| cards.len() > 1 && !card.is_default) else {
        return;
    };
    for variable in &fast.env {
        // Zink says which OpenGL is used, and the card only who draws.
        if !env.iter().any(|known| known.name == variable.name) {
            env.push(variable.clone());
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        cmp::Reverse,
        collections::HashMap,
        path::{Path, PathBuf},
        time::Duration,
    };

    use zbus::zvariant::OwnedValue;

    use super::Card;
    use crate::models::EnvVar;

    const NVIDIA: &str = "0x10de";
    const AMD: &str = "0x1002";
    const INTEL: &str = "0x8086";

    /// The service answers at once when it is there.
    const PATIENCE: Duration = Duration::from_secs(2);

    pub(super) async fn list() -> Vec<Card> {
        match tokio::time::timeout(PATIENCE, ask()).await {
            Ok(Ok(cards)) if cards.len() > 1 => return cards,
            Ok(Err(error)) => log::debug!("No switcheroo-control: {error}"),
            _ => {}
        }
        let has_driver = Path::new("/proc/driver/nvidia/version").is_file();
        of_kernel(Path::new("/sys/class/drm"), has_driver)
    }

    type Properties = HashMap<String, OwnedValue>;

    async fn ask() -> zbus::Result<Vec<Card>> {
        const NAME: &str = "net.hadess.SwitcherooControl";
        let system = zbus::Connection::system().await?;
        let answer = system
            .call_method(
                Some(NAME),
                "/net/hadess/SwitcherooControl",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &(NAME, "GPUs"),
            )
            .await?;
        let cards: OwnedValue = answer.body().deserialize()?;
        Ok(of_service(Vec::<Properties>::try_from(cards)?))
    }

    pub(super) fn of_service(answer: Vec<Properties>) -> Vec<Card> {
        fn read<T: TryFrom<OwnedValue>>(card: &Properties, name: &str) -> Option<T> {
            card.get(name)?.try_clone().ok()?.try_into().ok()
        }
        let is_discrete = |card: &Properties| read(card, "Discrete").unwrap_or(false);
        let cards: Vec<_> = answer
            .iter()
            .map(|card| Card {
                name: read(card, "Name").unwrap_or_default(),
                is_default: read(card, "Default").unwrap_or(false),
                is_fast: false,
                env: pairs(read(card, "Environment").unwrap_or_default()),
            })
            .collect();
        // Before 2.6 it doesn't say which are discrete. The other one than the
        // default is what its users take then.
        let fast = answer
            .iter()
            .position(is_discrete)
            .or_else(|| cards.iter().position(|card| !card.is_default));
        with_fast(cards, fast)
    }

    fn with_fast(mut cards: Vec<Card>, fast: Option<usize>) -> Vec<Card> {
        if let Some(card) = fast.and_then(|at| cards.get_mut(at)) {
            card.is_fast = true;
        }
        cards
    }

    /// Names and values in turns.
    fn pairs(words: Vec<String>) -> Vec<EnvVar> {
        words
            .as_chunks()
            .0
            .iter()
            .map(|[name, value]| EnvVar {
                name: name.clone(),
                value: value.clone(),
            })
            .filter(EnvVar::is_usable)
            .collect()
    }

    /// The cards in `folder`, where the kernel has `card0` and the like beside
    /// what is plugged into them.
    pub(super) fn of_kernel(folder: &Path, has_nvidia_driver: bool) -> Vec<Card> {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut found: Vec<(PathBuf, PathBuf)> = entries
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let number = name.strip_prefix("card")?;
                number.parse::<u32>().ok()?;
                let device = entry.path().join("device");
                // What is no PCI device draws nothing by itself.
                let address = device.canonicalize().ok()?;
                device.join("vendor").is_file().then_some((device, address))
            })
            .collect();
        found.sort_by(|a, b| a.1.cmp(&b.1));

        let text = |device: &Path, name: &str| {
            let text = std::fs::read_to_string(device.join(name)).unwrap_or_default();
            text.trim().to_string()
        };
        let speed = |device: &Path| {
            let vendor = match text(device, "vendor").as_str() {
                NVIDIA => 2,
                AMD => 1,
                _ => 0,
            };
            let memory = text(device, "mem_info_vram_total").parse().unwrap_or(0u64);
            (vendor, memory, text(device, "boot_vga") != "1")
        };
        let fast = (0..found.len()).max_by_key(|at| (speed(&found[*at].0), Reverse(*at)));
        let cards = found
            .iter()
            .map(|(device, address)| {
                let vendor = text(device, "vendor");
                Card {
                    name: match vendor.as_str() {
                        NVIDIA => "NVIDIA",
                        AMD => "AMD",
                        INTEL => "Intel",
                        other => other,
                    }
                    .to_string(),
                    is_default: text(device, "boot_vga") == "1",
                    is_fast: false,
                    env: variables(&vendor, address, has_nvidia_driver),
                }
            })
            .collect();
        with_fast(cards, fast)
    }

    fn variables(vendor: &str, address: &Path, has_nvidia_driver: bool) -> Vec<EnvVar> {
        let variable = |name: &str, value: &str| EnvVar {
            name: name.to_string(),
            value: value.to_string(),
        };
        // Naming NVIDIA's library without its driver leaves the game without
        // any OpenGL.
        if vendor == NVIDIA && has_nvidia_driver {
            return vec![
                variable("__NV_PRIME_RENDER_OFFLOAD", "1"),
                variable("__VK_LAYER_NV_optimus", "NVIDIA_only"),
                variable("__GLX_VENDOR_LIBRARY_NAME", "nvidia"),
            ];
        }
        // `1` would only mean another one than the default, which of three
        // cards can be the wrong one.
        let address = address.file_name().unwrap_or_default().to_string_lossy();
        let address = address.replace([':', '.'], "_");
        vec![variable("DRI_PRIME", &format!("pci-{address}"))]
    }

    #[cfg(test)]
    pub(super) fn value<'a, T: Into<zbus::zvariant::Value<'a>>>(value: T) -> OwnedValue {
        value.into().try_into().unwrap()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::path::Path;

    use super::{linux::*, *};

    fn named(env: &[EnvVar]) -> Vec<String> {
        env.iter()
            .map(|variable| format!("{}={}", variable.name, variable.value))
            .collect()
    }

    fn fast(cards: &[Card]) -> Vec<String> {
        let mut env = Vec::new();
        add_fast(cards, &mut env);
        named(&env)
    }

    /// As the kernel lists them, with what is plugged in beside them.
    fn kernel(dir: &Path, cards: &[(&str, &str, &str, u64)]) {
        for (at, (address, vendor, boot, memory)) in cards.iter().enumerate() {
            let device = dir.join("devices").join(address);
            std::fs::create_dir_all(&device).unwrap();
            std::fs::write(device.join("vendor"), format!("{vendor}\n")).unwrap();
            std::fs::write(device.join("boot_vga"), format!("{boot}\n")).unwrap();
            std::fs::write(device.join("mem_info_vram_total"), memory.to_string()).unwrap();
            let card = dir.join("drm").join(format!("card{at}"));
            std::fs::create_dir_all(&card).unwrap();
            std::os::unix::fs::symlink(&device, card.join("device")).unwrap();
            std::fs::create_dir_all(dir.join("drm").join(format!("card{at}-eDP-1"))).unwrap();
        }
    }

    #[test]
    fn the_kernel_says_which_card_is_the_fast_one() {
        let intel = ("0000:00:02.0", "0x8086", "1", 0);
        let nvidia = ("0000:01:00.0", "0x10de", "0", 0);
        for (cards, has_driver, expected) in [
            (
                &[intel, nvidia][..],
                true,
                &[
                    "__NV_PRIME_RENDER_OFFLOAD=1",
                    "__VK_LAYER_NV_optimus=NVIDIA_only",
                    "__GLX_VENDOR_LIBRARY_NAME=nvidia",
                ][..],
            ),
            (&[intel, nvidia], false, &["DRI_PRIME=pci-0000_01_00_0"]),
            // Two of AMD's, told apart by their memory.
            (
                &[
                    ("0000:03:00.0", "0x1002", "0", 8 << 30),
                    ("0000:07:00.0", "0x1002", "1", 512 << 20),
                ],
                false,
                &["DRI_PRIME=pci-0000_03_00_0"],
            ),
            // It is what games get anyway, or the only one.
            (
                &[
                    ("0000:01:00.0", "0x10de", "1", 0),
                    ("0000:00:02.0", "0x8086", "0", 0),
                ],
                true,
                &[],
            ),
            (&[nvidia], true, &[]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            kernel(dir.path(), cards);
            let listed = of_kernel(&dir.path().join("drm"), has_driver);
            assert_eq!(listed.len(), cards.len());
            assert_eq!(fast(&listed), expected);
        }
    }

    #[test]
    fn the_services_own_variables_are_taken() {
        let card = |name: &str, default: bool, discrete: Option<bool>, env: &[&str]| {
            let env: Vec<String> = env.iter().map(ToString::to_string).collect();
            let mut card = std::collections::HashMap::from([
                ("Name".to_string(), value(name.to_string())),
                ("Default".to_string(), value(default)),
                ("Environment".to_string(), value(env)),
            ]);
            card.extend(discrete.map(|discrete| ("Discrete".to_string(), value(discrete))));
            card
        };
        let slow = |discrete| card("Slow", true, discrete, &["DRI_PRIME", "0"]);
        let quick = |discrete| card("Quick", false, discrete, &["DRI_PRIME", "1", "A", "2", "B"]);
        for discrete in [[None, None], [Some(false), Some(true)]] {
            let cards = of_service(vec![slow(discrete[0]), quick(discrete[1])]);
            assert_eq!(fast(&cards), ["DRI_PRIME=1", "A=2"]);
            assert_eq!(cards[1].name, "Quick");
        }
        let desktop = of_service(vec![
            card("Quick", true, Some(true), &["A", "1"]),
            card("Slow", false, Some(false), &["A", "2"]),
        ]);
        assert!(fast(&desktop).is_empty());
    }

    #[test]
    fn zink_keeps_its_own_opengl() {
        let dir = tempfile::tempdir().unwrap();
        let cards = [
            ("0000:00:02.0", "0x8086", "1", 0),
            ("0000:01:00.0", "0x10de", "0", 0),
        ];
        kernel(dir.path(), &cards);
        let cards = of_kernel(&dir.path().join("drm"), true);
        let mut env = vec![EnvVar {
            name: "__GLX_VENDOR_LIBRARY_NAME".to_string(),
            value: "mesa".to_string(),
        }];
        add_fast(&cards, &mut env);
        assert_eq!(
            named(&env),
            [
                "__GLX_VENDOR_LIBRARY_NAME=mesa",
                "__NV_PRIME_RENDER_OFFLOAD=1",
                "__VK_LAYER_NV_optimus=NVIDIA_only"
            ]
        );
    }
}
