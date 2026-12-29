//! The rules that say for which computers and starts a part of a version file
//! counts.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use super::platform::Platform;

/// What a start of the game is, as far as rules ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feature {
    Demo,
    /// The window gets a size.
    CustomResolution,
    /// The game writes down what was played, for a launcher to offer it.
    QuickPlayLog,
    QuickPlayWorld,
    QuickPlayServer,
    QuickPlayRealms,
}

impl Feature {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "is_demo_user" => Self::Demo,
            "has_custom_resolution" => Self::CustomResolution,
            "has_quick_plays_support" => Self::QuickPlayLog,
            "is_quick_play_singleplayer" => Self::QuickPlayWorld,
            "is_quick_play_multiplayer" => Self::QuickPlayServer,
            "is_quick_play_realms" => Self::QuickPlayRealms,
            _ => return None,
        })
    }
}

pub type Features = BTreeSet<Feature>;

#[derive(Debug, Clone, Deserialize)]
pub struct Rule {
    action: Action,
    os: Option<OsRule>,
    features: Option<BTreeMap<String, bool>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Allow,
    #[serde(other)]
    Disallow,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OsRule {
    name: Option<String>,
    arch: Option<String>,
    /// A regular expression.
    version: Option<String>,
    version_range: Option<VersionRange>,
}

#[derive(Debug, Clone, Deserialize)]
struct VersionRange {
    min: Option<String>,
    max: Option<String>,
}

/// Whether what has `rules` counts. The last rule that applies decides, and
/// without any everything counts.
pub fn allow(rules: &[Rule], platform: &Platform, features: &Features) -> bool {
    rules
        .iter()
        .rfind(|rule| rule.applies(platform, features))
        .map_or(rules.is_empty(), |rule| rule.action == Action::Allow)
}

impl Rule {
    fn applies(&self, platform: &Platform, features: &Features) -> bool {
        self.os.as_ref().is_none_or(|os| os.matches(platform))
            && self.features.iter().flatten().all(|(name, wanted)| {
                let has = Feature::parse(name).is_some_and(|name| features.contains(&name));
                has == *wanted
            })
    }
}

impl OsRule {
    fn matches(&self, platform: &Platform) -> bool {
        let version = &platform.os_version;
        self.name
            .as_ref()
            .is_none_or(|name| name == platform.os.name())
            && self
                .arch
                .as_ref()
                .is_none_or(|arch| arch == platform.arch.name())
            && self.version.as_ref().is_none_or(|pattern| {
                regex::Regex::new(pattern).is_ok_and(|pattern| pattern.is_match(version))
            })
            && self.version_range.as_ref().is_none_or(|range| {
                // Two rules share a bound to split all versions between them,
                // so it belongs to only one of the two.
                range
                    .min
                    .as_ref()
                    .is_none_or(|min| numbers(version) >= numbers(min))
                    && range
                        .max
                        .as_ref()
                        .is_none_or(|max| numbers(version) < numbers(max))
            })
    }
}

fn numbers(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map(|number| number.parse().unwrap_or(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::platform::{Arch, Os};
    use serde_json::json;

    fn platform(os: Os, arch: Arch, os_version: &str) -> Platform {
        Platform {
            os,
            arch,
            os_version: os_version.to_string(),
        }
    }

    fn allowed(rules: serde_json::Value, platform: &Platform, features: &[Feature]) -> bool {
        let rules: Vec<Rule> = serde_json::from_value(rules).unwrap();
        allow(&rules, platform, &features.iter().copied().collect())
    }

    #[test]
    fn the_last_rule_that_applies_decides() {
        let linux = platform(Os::Linux, Arch::X64, "6.1");
        let mac = platform(Os::MacOs, Arch::Arm64, "15.1");
        let not_mac = json!([
            {"action": "allow"},
            {"action": "disallow", "os": {"name": "osx"}}
        ]);
        assert!(allowed(not_mac.clone(), &linux, &[]));
        assert!(!allowed(not_mac, &mac, &[]));
        assert!(allowed(json!([]), &mac, &[]));
        let only_mac = json!([{"action": "allow", "os": {"name": "osx"}}]);
        assert!(allowed(only_mac.clone(), &mac, &[]));
        assert!(!allowed(only_mac, &linux, &[]));
    }

    #[test]
    fn a_system_is_matched_by_version_and_processor() {
        let windows = |version| platform(Os::Windows, Arch::X64, version);
        let old_mac =
            json!([{"action": "allow", "os": {"name": "osx", "version": "^10\\.5\\.\\d$"}}]);
        assert!(allowed(
            old_mac.clone(),
            &platform(Os::MacOs, Arch::X64, "10.5.8"),
            &[]
        ));
        assert!(!allowed(
            old_mac,
            &platform(Os::MacOs, Arch::X64, "15.5.8"),
            &[]
        ));
        let range = |key: &str| json!([{"action": "allow", "os": {"name": "windows", "versionRange": {key: "10.0.17134"}}}]);
        for (version, new) in [
            ("10.0.17134", true),
            ("10.0.26100", true),
            ("10.0.9999", false),
        ] {
            assert_eq!(
                allowed(range("min"), &windows(version), &[]),
                new,
                "{version}"
            );
            assert_eq!(
                allowed(range("max"), &windows(version), &[]),
                !new,
                "{version}"
            );
        }
        let x86 = json!([{"action": "allow", "os": {"arch": "x86"}}]);
        assert!(!allowed(x86.clone(), &windows("10.0"), &[]));
        assert!(allowed(x86, &platform(Os::Windows, Arch::X86, "10.0"), &[]));
        // A pattern that is none matches nothing.
        assert!(!allowed(
            json!([{"action": "allow", "os": {"version": "("}}]),
            &windows("10.0"),
            &[]
        ));
    }

    #[test]
    fn features_have_to_be_as_the_rule_says() {
        let linux = platform(Os::Linux, Arch::X64, "6.1");
        let demo = json!([{"action": "allow", "features": {"is_demo_user": true}}]);
        assert!(allowed(demo.clone(), &linux, &[Feature::Demo]));
        assert!(!allowed(demo, &linux, &[Feature::CustomResolution]));
        let unknown = json!([{"action": "allow", "features": {"is_from_the_future": true}}]);
        assert!(!allowed(unknown, &linux, &[Feature::Demo]));
    }
}
