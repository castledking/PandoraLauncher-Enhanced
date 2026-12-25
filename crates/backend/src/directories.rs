use std::{path::Path, sync::Arc};

pub struct LauncherDirectories {
    pub instances_dir: Arc<Path>,
    pub servers_dir: Arc<Path>,
    /// Hytale dedicated servers, out of the way of the Minecraft folders older versions scan.
    pub hytale_servers_dir: Arc<Path>,

    pub synced_dir: Arc<Path>,
    pub skin_library_dir: Arc<Path>,

    pub metadata_dir: Arc<Path>,

    pub assets_root_dir: Arc<Path>,
    pub assets_index_dir: Arc<Path>,
    pub assets_objects_dir: Arc<Path>,
    pub virtual_legacy_assets_dir: Arc<Path>,

    pub libraries_dir: Arc<Path>,
    pub log_configs_dir: Arc<Path>,
    pub runtime_base_dir: Arc<Path>,

    pub sandbox_dir: Arc<Path>,

    pub content_library_dir: Arc<Path>,
    pub content_meta_dir: Arc<Path>,

    pub temp_dir: Arc<Path>,
    pub temp_natives_base_dir: Arc<Path>,

    /// Copies of the launcher's own files, see [`crate::backups`].
    pub backups_dir: Arc<Path>,

    pub root_launcher_dir: Arc<Path>,
    pub config_json: Arc<Path>,
    pub accounts_json: Arc<Path>,
}

impl LauncherDirectories {
    pub fn new(launcher_dir: Arc<Path>) -> Self {
        let instances_dir = launcher_dir.join("instances");
        let servers_dir = launcher_dir.join("servers");
        let hytale_servers_dir = launcher_dir.join("games").join("hytale").join("servers");

        let synced_dir = launcher_dir.join("synced");
        let skin_library_dir = launcher_dir.join("skins");

        let metadata_dir = launcher_dir.join("metadata");

        let assets_root_dir = launcher_dir.join("assets");
        let assets_index_dir = assets_root_dir.join("indexes");
        let assets_objects_dir = assets_root_dir.join("objects");
        let virtual_legacy_assets_dir = assets_index_dir.join("virtual").join("legacy");

        let libraries_dir = launcher_dir.join("libraries");

        let log_configs_dir = launcher_dir.join("logconfigs");

        let runtime_base_dir = launcher_dir.join("runtime");

        let sandbox_dir = launcher_dir.join("sandbox");

        let content_library_dir = launcher_dir.join("contentlibrary");
        let content_meta_dir = launcher_dir.join("contentmeta");

        let temp_dir = launcher_dir.join("temp");
        let temp_natives_base_dir = temp_dir.join("natives");

        let backups_dir = launcher_dir.join("backups");

        let config_json = launcher_dir.join("config.json");
        let accounts_json = launcher_dir.join("accounts.json");

        Self {
            instances_dir: instances_dir.into(),
            servers_dir: servers_dir.into(),
            hytale_servers_dir: hytale_servers_dir.into(),

            synced_dir: synced_dir.into(),
            skin_library_dir: skin_library_dir.into(),

            metadata_dir: metadata_dir.into(),

            assets_root_dir: assets_root_dir.into(),
            assets_index_dir: assets_index_dir.into(),
            assets_objects_dir: assets_objects_dir.into(),
            virtual_legacy_assets_dir: virtual_legacy_assets_dir.into(),

            libraries_dir: libraries_dir.into(),
            log_configs_dir: log_configs_dir.into(),
            runtime_base_dir: runtime_base_dir.into(),

            sandbox_dir: sandbox_dir.into(),

            content_library_dir: content_library_dir.into(),
            content_meta_dir: content_meta_dir.into(),

            temp_dir: temp_dir.into(),
            temp_natives_base_dir: temp_natives_base_dir.into(),

            backups_dir: backups_dir.into(),

            root_launcher_dir: launcher_dir.into(),
            config_json: config_json.into(),
            accounts_json: accounts_json.into(),
        }
    }
}
