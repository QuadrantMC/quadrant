pub use quadrant_core::{
    account::mod_uploads::{ModUploads, UploadOutcome},
    unknown_mods::UnknownModFiles,
};

host_commands! {
    list_unknown_mods(modpack: String) -> UnknownModFiles;
    upload_unknown_mod(modpack: String, file_name: String, reference_existing: bool) -> UploadOutcome;
}

account_commands! {
    get_mod_uploads() -> ModUploads;
    delete_mod_upload(id: String) -> ();
}
