pub use quadrant_core::account::mod_uploads::{ModUploads, UnknownModFiles, UploadOutcome};

host_commands! {
    list_unknown_mods(modpack: String) -> UnknownModFiles;
    get_mod_uploads() -> ModUploads;
    delete_mod_upload(id: String) -> ();
    upload_unknown_mod(modpack: String, file_name: String, reference_existing: bool, nsfw: bool) -> UploadOutcome;
    mod_upload_link(id: String) -> String;
}
