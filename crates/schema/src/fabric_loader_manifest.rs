use serde::Deserialize;
use ustr::Ustr;

#[derive(Deserialize, Debug)]
#[cfg_attr(debug_assertions, serde(deny_unknown_fields))]
pub struct FabricLoaderManifest(pub Vec<FabricLoaderVersion>);

#[derive(Deserialize, Debug)]
#[cfg_attr(debug_assertions, serde(deny_unknown_fields))]
pub struct FabricLoaderVersion {
    pub separator: Ustr,
    pub build: usize,
    pub maven: Ustr,
    pub version: Ustr,
    pub stable: bool,
}
