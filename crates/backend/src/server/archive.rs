//! Servers for the Minecraft versions Mojang doesn't offer one for: every Beta, and the releases up
//! to 1.2.4. Mojang's manifest only has the client for those, so the jars come from the archives
//! that kept them, checked against the checksums here.

use std::{
    io::{Read, Write},
    path::Path,
    sync::Arc,
};

use bridge::modal_action::ProgressTracker;
use ustr::Ustr;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use super::provision::{ProvisionError, ProvisionedServer, ServerLaunchTarget};
use crate::BackendState;

const BETACRAFT: &str = "https://files.betacraft.uk/server-archive";
const OMNIARCHIVE: &str = "https://vault.omniarchive.uk/archive/java";

/// Where servers up to Beta 1.7.3 ask whether a player is logged in. It now only redirects to
/// https, which they don't follow, so they turn everyone away while `online-mode` is on.
const OLD_LOGIN_CHECK: &[u8] = b"http://www.minecraft.net/game/checkserver.jsp?user=";
/// Where Mojang moved it in Beta 1.8, which still answers.
const LOGIN_CHECK: &[u8] = b"http://session.minecraft.net/game/checkserver.jsp?user=";

pub(super) struct ArchivedServer {
    /// The client version it is for, as Mojang names it. A few clients never had a server of the
    /// same name and get the newest one that speaks their protocol.
    version: &'static str,
    betacraft: &'static str,
    omniarchive: Option<&'static str>,
    sha256: &'static str,
}

const ARCHIVED_SERVERS: &[ArchivedServer] = &[
    ArchivedServer {
        version: "1.2.4",
        betacraft: "release/1.2/1.2.4.jar",
        omniarchive: Some("server-release/1.2/1.2.4.jar"),
        sha256: "6b6e4cdd448bb3f5c8943b5fcac2bbbd0ceb716f5c73deaf2888a1366d2539ca",
    },
    ArchivedServer {
        version: "1.2.3",
        betacraft: "release/1.2/1.2.3.jar",
        omniarchive: Some("server-release/1.2/1.2.3.jar"),
        sha256: "7251feae7527569de15eb10e79839d2d254fe5095d0fe46d29034fc90a3514d1",
    },
    ArchivedServer {
        version: "1.2.2",
        betacraft: "release/1.2/1.2.2.jar",
        omniarchive: Some("server-release/1.2/1.2.2.jar"),
        sha256: "55a272924d52bd6ed3af852a3b017d2e4db8760939ede9c87067f518047718ec",
    },
    ArchivedServer {
        version: "1.2.1",
        betacraft: "release/1.2/1.2.1.jar",
        omniarchive: Some("server-release/1.2/1.2.1.jar"),
        sha256: "f705cd0709f2dfc19da352768903ff0298e0c150b534e7a959398682fe502b8a",
    },
    ArchivedServer {
        version: "1.1",
        betacraft: "release/1.1/1.1.jar",
        omniarchive: Some("server-release/1.1/1.1.jar"),
        sha256: "96de0fcc7f9e90d32488ae6710caaa9a3fe94584eca6e7c6b13a2df0707419e1",
    },
    ArchivedServer {
        version: "1.0",
        betacraft: "release/1.0/1.0.1.jar",
        omniarchive: None,
        sha256: "985c5aaacf1a27ae1579a41190d2ecff0007b869ce68b57d893a6c6613ee2618",
    },
    ArchivedServer {
        version: "b1.8.1",
        betacraft: "beta/b1.8.1.jar",
        omniarchive: Some("server-beta/b1.8/b1.8.1.jar"),
        sha256: "abb7c8a5b9ab5bab3fd3cedb7a42394d866ccd9ee5dce792ae82281910106452",
    },
    ArchivedServer {
        version: "b1.8",
        betacraft: "beta/b1.8.jar",
        omniarchive: Some("server-beta/b1.8/b1.8.jar"),
        sha256: "54b9411fcb4efd526a64d9ba807dc98b6fa7eb53045b60c77c811f3dbdf585ae",
    },
    ArchivedServer {
        version: "b1.7.3",
        betacraft: "beta/b1.7.3.jar",
        omniarchive: Some("server-beta/b1.7/b1.7.3.jar"),
        sha256: "033a127e4a25a60b038f15369c89305a3d53752242a1cff11ae964954e79ba4d",
    },
    ArchivedServer {
        version: "b1.7.2",
        betacraft: "beta/b1.7.2.jar",
        omniarchive: Some("server-beta/b1.7/b1.7.2.jar"),
        sha256: "05990438eab2055fd5908edd34926f2665ae89683c88a4fa4f660ef23b6110b3",
    },
    ArchivedServer {
        version: "b1.7",
        betacraft: "beta/b1.7.jar",
        omniarchive: Some("server-beta/b1.7/b1.7.jar"),
        sha256: "af2de079b6b30286c205d9491f62a4cff1136631142ae5a64bfb5ab76e62828e",
    },
    ArchivedServer {
        version: "b1.6.6",
        betacraft: "beta/b1.6.6.jar",
        omniarchive: Some("server-beta/b1.6/b1.6.6.jar"),
        sha256: "af36c9c708ec9b322378acb319b0da8a1d76ac2185c595a077d0c069835b8916",
    },
    ArchivedServer {
        version: "b1.6.5",
        betacraft: "beta/b1.6.5.jar",
        omniarchive: Some("server-beta/b1.6/b1.6.5.jar"),
        sha256: "310ee8fb3f218ff8bd7ac95f8fa3b55c1690d4b0c76c57140f12de5d59a9d91d",
    },
    ArchivedServer {
        version: "b1.6.4",
        betacraft: "beta/b1.6.4.jar",
        omniarchive: Some("server-beta/b1.6/b1.6.4.jar"),
        sha256: "8dc82d514b3efc6b26b5a50dcdddf97c115fa29deba15934100a3950172e7f80",
    },
    ArchivedServer {
        version: "b1.6.3",
        betacraft: "beta/b1.6.3.jar",
        omniarchive: Some("server-beta/b1.6/b1.6.3.jar"),
        sha256: "75ed7819002209dc564b476ce666dd8c98727afdfaf238f5a209ef7149193360",
    },
    ArchivedServer {
        version: "b1.6.2",
        betacraft: "beta/b1.6.2.jar",
        omniarchive: Some("server-beta/b1.6/b1.6.2.jar"),
        sha256: "533a0616cf6518fc2ffa473c4939cf9aca5655f116cca697018161b7bf93b9a8",
    },
    ArchivedServer {
        version: "b1.6.1",
        betacraft: "beta/b1.6.1.jar",
        omniarchive: Some("server-beta/b1.6/b1.6.1.jar"),
        sha256: "3604e04db48e78dfd17ad93d7cd38cf5c8b2b2bdd79fb32380f546b0583c8139",
    },
    ArchivedServer {
        version: "b1.6",
        betacraft: "beta/b1.6.jar",
        omniarchive: Some("server-beta/b1.6/b1.6.jar"),
        sha256: "00b26ba122135e7da53e48b7a17f2a56e80452b6d3dba77c2487532b0bd558f3",
    },
    ArchivedServer {
        version: "b1.5_01",
        betacraft: "beta/b1.5_01.jar",
        omniarchive: Some("server-beta/b1.5/b1.5_01.jar"),
        sha256: "aa3b415cba1bea6214b8bbcaa82aac95efd545e976cd9d87dfc942e5d29c5932",
    },
    ArchivedServer {
        version: "b1.5",
        betacraft: "beta/b1.5.jar",
        omniarchive: Some("server-beta/b1.5/b1.5.jar"),
        sha256: "113281fec6fbe8e26f01168eef7980fdc726369d14dff9b9753a6395b1a0bbdf",
    },
    ArchivedServer {
        version: "b1.4_01",
        betacraft: "beta/b1.4_01.jar",
        omniarchive: Some("server-beta/b1.4/b1.4_01.jar"),
        sha256: "40c21e165d361bed94c90cdc5e09e3353c9bc527f6a67ee47675388636920144",
    },
    ArchivedServer {
        version: "b1.4",
        betacraft: "beta/b1.4.jar",
        omniarchive: Some("server-beta/b1.4/b1.4.jar"),
        sha256: "59572e61e6bf84669525f134c5b14e74ac8bdd647ab09a26d5f6c6716464053e",
    },
    ArchivedServer {
        version: "b1.3_01",
        betacraft: "beta/b1.3-1731.jar",
        omniarchive: Some("server-beta/b1.3/b1.3-1731.jar"),
        sha256: "4cac207200bd058b6eee9dab6ffc50ce2b64cda33ad2a65231b2a68eaef536f8",
    },
    ArchivedServer {
        version: "b1.3b",
        betacraft: "beta/b1.3-1731.jar",
        omniarchive: Some("server-beta/b1.3/b1.3-1731.jar"),
        sha256: "4cac207200bd058b6eee9dab6ffc50ce2b64cda33ad2a65231b2a68eaef536f8",
    },
    ArchivedServer {
        version: "b1.2_02",
        betacraft: "beta/b1.2_01.jar",
        omniarchive: Some("server-beta/b1.2/b1.2_01.jar"),
        sha256: "3f265449f5a44a0e0740f68887a241124effce6c1a46d922848bdc081ccb38e5",
    },
    ArchivedServer {
        version: "b1.2_01",
        betacraft: "beta/b1.2_01.jar",
        omniarchive: Some("server-beta/b1.2/b1.2_01.jar"),
        sha256: "3f265449f5a44a0e0740f68887a241124effce6c1a46d922848bdc081ccb38e5",
    },
    ArchivedServer {
        version: "b1.2",
        betacraft: "beta/b1.2.jar",
        omniarchive: Some("server-beta/b1.2/b1.2.jar"),
        sha256: "d86e6a2527bb34c2b1ca1cc1047974cc745cb9dee486d0a2352198e7fa4522e4",
    },
    ArchivedServer {
        version: "b1.1_02",
        betacraft: "beta/b1.1_02.jar",
        omniarchive: Some("server-beta/b1.1/b1.1_02.jar"),
        sha256: "da4f2217dee1364ab1eb2b8a1b1ac92f315ca734d00d8d80e757fbfc39bb0405",
    },
    ArchivedServer {
        version: "b1.1_01",
        betacraft: "beta/b1.1_01.jar",
        omniarchive: Some("server-beta/b1.1/b1.1_01.jar"),
        sha256: "7b4fbd964f4b321770a1551cf5eb941e182fda666ebcf3a5529c4172f41e7772",
    },
    ArchivedServer {
        version: "b1.0.2",
        betacraft: "beta/b1.0_01.jar",
        omniarchive: Some("server-beta/b1.0/b1.0_01.jar"),
        sha256: "9512d38480fa2cefb51c2353bf42092d3e7b30b565b34d41212bd764b120b173",
    },
    ArchivedServer {
        version: "b1.0_01",
        betacraft: "beta/b1.0_01.jar",
        omniarchive: Some("server-beta/b1.0/b1.0_01.jar"),
        sha256: "9512d38480fa2cefb51c2353bf42092d3e7b30b565b34d41212bd764b120b173",
    },
    ArchivedServer {
        version: "b1.0",
        betacraft: "beta/b1.0.jar",
        omniarchive: Some("server-beta/b1.0/b1.0.jar"),
        sha256: "19e399fbb8987b2c181125932895209bfbb2112400d371a0c05f053255724b33",
    },
];

pub(super) fn archived_server(version: &str) -> Option<&'static ArchivedServer> {
    ARCHIVED_SERVERS.iter().find(|server| server.version == version)
}

impl BackendState {
    pub(super) async fn provision_archived(
        self: &Arc<Self>,
        server: &ArchivedServer,
        server_dir: &Path,
        version: Ustr,
        tracker: &ProgressTracker,
    ) -> Result<ProvisionedServer, ProvisionError> {
        let jar: Arc<str> = format!("vanilla-{version}.jar").into();
        let target = server_dir.join(&*jar);

        if !target.is_file() {
            let original = server_dir.join(format!("vanilla-{version}.jar.original"));
            self.download_archived(server, &original, tracker).await?;

            let written = target.clone();
            tokio::task::spawn_blocking(move || {
                repair_login_check(&original, &written)?;
                _ = std::fs::remove_file(&original);
                Ok::<_, std::io::Error>(())
            })
            .await
            .map_err(|err| format!("Unable to prepare the server: {err}"))?
            .map_err(|err| format!("Unable to prepare the server: {err}"))?;
        }

        Ok(ProvisionedServer {
            target: ServerLaunchTarget::Java {
                jar,
                extra_args: Vec::new(),
            },
            build: None,
        })
    }

    async fn download_archived(
        self: &Arc<Self>,
        server: &ArchivedServer,
        target: &Path,
        tracker: &ProgressTracker,
    ) -> Result<(), ProvisionError> {
        let url = format!("{BETACRAFT}/{}", server.betacraft);
        let result = self.download_server_file(&url, target, Some(server.sha256), tracker).await;
        let (Err(err), Some(mirror)) = (&result, server.omniarchive) else {
            return result;
        };
        log::warn!("Unable to get the {} server from BetaCraft, trying Omniarchive: {err}", server.version);
        let url = format!("{OMNIARCHIVE}/{mirror}");
        self.download_server_file(&url, target, Some(server.sha256), tracker).await
    }
}

/// Copies the server jar at `original` to `target`, with the login check pointed at the address
/// that still answers. A jar that already uses that one is copied as it is.
fn repair_login_check(original: &Path, target: &Path) -> std::io::Result<()> {
    let mut archive = ZipArchive::new(std::fs::File::open(original)?)?;
    let partial = target.with_extension("jar.partial");
    let mut writer = ZipWriter::new(std::fs::File::create(&partial)?);

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if entry.name().ends_with(".class") {
            let mut class = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut class)?;
            if let Some(repaired) = replace_class_string(&class, OLD_LOGIN_CHECK, LOGIN_CHECK) {
                let options =
                    SimpleFileOptions::default().last_modified_time(entry.last_modified().unwrap_or_default());
                writer.start_file(entry.name().to_owned(), options)?;
                writer.write_all(&repaired)?;
                continue;
            }
        }
        drop(entry);
        writer.raw_copy_file(archive.by_index_raw(index)?)?;
    }

    writer.finish()?;
    std::fs::rename(&partial, target)
}

/// Replaces a string in a class file's constant pool, where it is stored behind a tag and its
/// length. Everything else refers to it by index, so nothing has to move with it.
fn replace_class_string(class: &[u8], from: &[u8], to: &[u8]) -> Option<Vec<u8>> {
    let constant = |text: &[u8]| {
        const UTF8_TAG: u8 = 1;
        let mut constant = vec![UTF8_TAG];
        constant.extend((text.len() as u16).to_be_bytes());
        constant.extend(text);
        constant
    };
    let from = constant(from);
    let at = class.windows(from.len()).position(|window| window == from)?;
    Some([&class[..at], &constant(to), &class[at + from.len()..]].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_beta_mojang_lists_has_a_server() {
        for version in [
            "b1.8.1", "b1.8", "b1.7.3", "b1.7.2", "b1.7", "b1.6.6", "b1.6.5", "b1.6.4", "b1.6.3", "b1.6.2", "b1.6.1",
            "b1.6", "b1.5_01", "b1.5", "b1.4_01", "b1.4", "b1.3_01", "b1.3b", "b1.2_02", "b1.2_01", "b1.2", "b1.1_02",
            "b1.1_01", "b1.0.2", "b1.0_01", "b1.0",
        ] {
            assert!(archived_server(version).is_some(), "{version} has no server");
        }
        // Mojang has servers from here on
        assert!(archived_server("1.2.5").is_none());
    }

    #[test]
    fn archived_servers_are_listed_once_with_a_whole_checksum() {
        for (index, server) in ARCHIVED_SERVERS.iter().enumerate() {
            assert!(server.sha256.len() == 64 && server.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()));
            assert!(
                ARCHIVED_SERVERS[index + 1..].iter().all(|other| other.version != server.version),
                "{} is listed twice",
                server.version
            );
        }
    }

    /// A class file's start, with `text` as one of the strings in its constant pool.
    fn class_with(text: &[u8]) -> Vec<u8> {
        let mut class = b"\xCA\xFE\xBA\xBE\x00\x00\x00\x31\x00\x03".to_vec();
        class.push(1);
        class.extend((text.len() as u16).to_be_bytes());
        class.extend(text);
        class.extend(b"\x01\x00\x04Code");
        class
    }

    #[test]
    fn the_login_check_moves_to_the_address_that_answers() {
        let folder = std::env::temp_dir().join(format!("pandora-login-check-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&folder).unwrap();
        let (original, target) = (folder.join("server.jar.original"), folder.join("server.jar"));
        let mut writer = ZipWriter::new(std::fs::File::create(&original).unwrap());
        for (name, contents) in [
            ("META-INF/MANIFEST.MF", b"Main-Class: a\r\n".to_vec()),
            ("a.class", class_with(b"something else")),
            ("b.class", class_with(OLD_LOGIN_CHECK)),
        ] {
            writer.start_file(name, SimpleFileOptions::default()).unwrap();
            writer.write_all(&contents).unwrap();
        }
        writer.finish().unwrap();

        repair_login_check(&original, &target).unwrap();

        let mut archive = ZipArchive::new(std::fs::File::open(&target).unwrap()).unwrap();
        let mut read = |name: &str| {
            let mut contents = Vec::new();
            archive.by_name(name).unwrap().read_to_end(&mut contents).unwrap();
            contents
        };
        assert_eq!(read("META-INF/MANIFEST.MF"), b"Main-Class: a\r\n");
        assert_eq!(read("a.class"), class_with(b"something else"));
        assert_eq!(read("b.class"), class_with(LOGIN_CHECK));
        _ = std::fs::remove_dir_all(&folder);
    }
}
