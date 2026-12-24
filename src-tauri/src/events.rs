//! The names and the JSON the React code knows the host's events by.

use quadrant_core::events::{HostEvent, ModStage};
use serde_json::{Value, json};

/// `None` for an event the React code doesn't know.
pub fn wire(event: HostEvent) -> Option<(&'static str, Value)> {
    let message = match event {
        HostEvent::ModProgress(install) => (
            match install.stage {
                ModStage::Download => "modDownloadProgress",
                ModStage::Install => "modInstallProgress",
            },
            json!({ "modId": install.mod_id, "progress": install.progress.percent() }),
        ),
        HostEvent::ModpackDownloadProgress { progress, .. } => {
            ("modpackDownloadProgress", json!(progress.fraction()))
        }
        HostEvent::ExportProgress(progress) => {
            ("quadrantExportProgress", json!(progress.fraction()))
        }
        HostEvent::SettingChanged(key) => ("configChanged", json!(key)),
        HostEvent::ModpackSyncWarning(warning) => ("modpackSyncWarning", json!(warning)),
        HostEvent::ModpackShared(shared) => ("quadrantShareSubmission", json!(shared)),
        HostEvent::NotificationsChanged(notifications) => {
            ("refreshNotifications", json!(notifications))
        }
        HostEvent::AccountChanged => ("recheckAccountToken", Value::Null),
        // An empty id has the renderer list every modpack again.
        HostEvent::SyncedModpacksChanged { modpack_id } => (
            "refreshSyncedModpacks",
            json!(modpack_id.unwrap_or_default()),
        ),
        HostEvent::ModpackPushFailed { .. } | HostEvent::ModpackDownloadFailed { .. } => {
            return None;
        }
    };
    Some(message)
}

#[cfg(test)]
mod tests {
    use quadrant_core::{
        account::{id::Notification, quadrant_share::QuadrantShareSubmissionResponse},
        events::{ModProgress, ModpackSyncWarning, Progress},
    };

    use super::*;

    /// The payload as text, so that a whole number and a fraction differ.
    #[track_caller]
    fn assert_wire(event: HostEvent, name: &str, payload: &str) {
        let (sent_name, sent) = wire(event).unwrap();
        assert_eq!((sent_name, sent.to_string().as_str()), (name, payload));
    }

    #[test]
    fn mod_progress_is_a_whole_percentage() {
        let install = |stage, progress| {
            HostEvent::ModProgress(ModProgress {
                mod_id: "sodium".to_string(),
                modpack: Some("Alpha".to_string()),
                stage,
                progress,
            })
        };
        assert_wire(
            install(ModStage::Download, Progress::new(0.426)),
            "modDownloadProgress",
            r#"{"modId":"sodium","progress":43}"#,
        );
        assert_wire(
            install(ModStage::Install, Progress::DONE),
            "modInstallProgress",
            r#"{"modId":"sodium","progress":100}"#,
        );
    }

    #[test]
    fn modpack_progress_is_a_fraction_without_the_modpack() {
        let download = |progress| HostEvent::ModpackDownloadProgress {
            modpack: "Alpha".to_string(),
            progress,
        };
        assert_wire(
            download(Progress::new(0.5)),
            "modpackDownloadProgress",
            "0.5",
        );
        assert_wire(download(Progress::DONE), "modpackDownloadProgress", "1.0");
    }

    #[test]
    fn export_progress_is_a_fraction() {
        assert_wire(
            HostEvent::ExportProgress(Progress::new(0.25)),
            "quadrantExportProgress",
            "0.25",
        );
    }

    #[test]
    fn a_changed_setting_is_its_key() {
        assert_wire(
            HostEvent::SettingChanged("uiScale".to_string()),
            "configChanged",
            r#""uiScale""#,
        );
    }

    #[test]
    fn a_sync_warning_is_in_camel_case() {
        let warning = HostEvent::ModpackSyncWarning(ModpackSyncWarning {
            modpack_id: "modpack-7".to_string(),
            name: "Alpha".to_string(),
            applied: true,
            online_mods: Vec::new(),
            unverified_mods: vec!["Sodium".to_string(), "Lithium".to_string()],
            uploaded_mods: vec!["Shared.jar".to_string()],
        });
        let (name, payload) = wire(warning).unwrap();
        assert_eq!(name, "modpackSyncWarning");
        assert_eq!(
            payload,
            json!({
                "modpackId": "modpack-7",
                "name": "Alpha",
                "applied": true,
                "onlineMods": [],
                "unverifiedMods": ["Sodium", "Lithium"],
                "uploadedMods": ["Shared.jar"],
            })
        );
    }

    #[test]
    fn a_share_is_the_apis_answer() {
        assert_wire(
            HostEvent::ModpackShared(QuadrantShareSubmissionResponse {
                code: 1234567,
                uses_left: 9,
            }),
            "quadrantShareSubmission",
            r#"{"code":1234567,"uses_left":9}"#,
        );
    }

    #[test]
    fn notifications_are_as_the_api_lists_them() {
        let notification = Notification {
            notification_id: "id".to_string(),
            user_id: "user".to_string(),
            notification_type: None,
            resource_id: Some("modpack-7".to_string()),
            message: "{}".to_string(),
            created_at: "2026-12-01T00:00:00Z".to_string(),
            created_at_unix: 1_796_083_200,
            read: false,
        };
        let (name, payload) = wire(HostEvent::NotificationsChanged(vec![notification])).unwrap();
        assert_eq!(name, "refreshNotifications");
        assert_eq!(
            payload,
            json!([{
                "notification_id": "id",
                "user_id": "user",
                "notification_type": null,
                "resource_id": "modpack-7",
                "message": "{}",
                "created_at": "2026-12-01T00:00:00Z",
                "created_at_unix": 1_796_083_200,
                "read": false,
            }])
        );
        assert_wire(
            HostEvent::NotificationsChanged(Vec::new()),
            "refreshNotifications",
            "[]",
        );
    }

    #[test]
    fn a_changed_account_says_nothing_more() {
        assert_wire(HostEvent::AccountChanged, "recheckAccountToken", "null");
    }

    #[test]
    fn a_changed_cloud_modpack_is_its_id_and_any_of_them_an_empty_one() {
        let changed = |modpack_id: Option<&str>| HostEvent::SyncedModpacksChanged {
            modpack_id: modpack_id.map(str::to_string),
        };
        assert_wire(
            changed(Some("modpack-7")),
            "refreshSyncedModpacks",
            r#""modpack-7""#,
        );
        assert_wire(changed(None), "refreshSyncedModpacks", r#""""#);
    }

    #[test]
    fn what_failed_is_not_sent() {
        let modpack = || "Alpha".to_string();
        let push = HostEvent::ModpackPushFailed { modpack: modpack() };
        assert_eq!(wire(push), None);
        let download = HostEvent::ModpackDownloadFailed { modpack: modpack() };
        assert_eq!(wire(download), None);
    }
}
