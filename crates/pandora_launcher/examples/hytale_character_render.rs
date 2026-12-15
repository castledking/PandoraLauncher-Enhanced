//! Renders the Hytale player Quickplay shows, from the Hytale assets on this computer, to PNGs.
//!
//! cargo run -p pandora_launcher --example hytale_character_render -- <out dir> [skin.json]
//!
//! The assets are read where they are: the official install's `Assets.zip` (release, then
//! pre-release), with an isolated empty launcher folder. Nothing is signed in and
//! nothing is fetched. Without `skin.json` the default player is drawn; with it, the skin in it,
//! either bare or as PlayerDB serves it (`{"skin": {...}}`).

use std::{path::PathBuf, time::Instant};

use bridge::{message::MessageToBackend, quit::QuitCoordinator};
use frontend::hytale_renderer::{ASPECT_RATIO, HytalePose, render_hytale_3d};

fn main() {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().expect("usage: hytale_character_render <out dir> [skin.json]"));
    let skin = args.next().map(|path| {
        let value: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        value.get("skin").cloned().unwrap_or(value)
    });
    std::fs::create_dir_all(&out).unwrap();

    let scratch = tempfile::tempdir().unwrap();
    let launcher_dir = scratch.path().to_path_buf();
    if let Some(skin) = &skin {
        // A stand-in player whose skin was just looked up, so it's drawn without asking PlayerDB
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let account = serde_json::json!({
            "profile": {"uuid": "00000000-0000-0000-0000-000000000000", "username": "Player"},
            "skin": skin,
            "skin_checked": now,
        });
        std::fs::write(launcher_dir.join("hytale_account.json"), account.to_string()).unwrap();
    }

    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (backend_recv, backend_handle, _frontend_recv, frontend_handle) = bridge::handle::create_pair();
    let quit = QuitCoordinator::new(Box::new(|| {}));
    backend::start(runtime, launcher_dir.into(), frontend_handle, backend_handle.clone(), backend_recv, quit);

    let started = Instant::now();
    let (send, recv) = tokio::sync::oneshot::channel();
    backend_handle.send(MessageToBackend::GetHytaleCharacter {
        default: skin.is_none(),
        channel: send,
    });
    let character = recv.blocking_recv().unwrap().expect("no Hytale assets found in the official install");
    println!(
        "put together in {:?}: {} nodes, {} textures, idle {}",
        started.elapsed(),
        character.nodes.len(),
        character.textures.len(),
        character.idle.as_ref().map(|idle| idle.tracks.len()).unwrap_or(0)
    );

    let height = 720;
    let width = (height as f64 * ASPECT_RATIO).round() as u32;
    let angles = [
        ("front", 18.0, 6.0),
        ("side", 90.0, 0.0),
        ("back", 180.0, 6.0),
        ("three_quarter", -35.0, 10.0),
    ];
    for (name, yaw, pitch) in angles {
        let started = Instant::now();
        let pose = HytalePose {
            time: 0.9,
            head_pitch: if name == "front" { 12.0 } else { 0.0 },
            head_yaw: 0.0,
        };
        let image = render_hytale_3d(&character, width, height, yaw, pitch, &pose, Some("Player"), 1.0).unwrap();
        let elapsed = started.elapsed();
        let path = out.join(format!("{name}.png"));
        image.save(&path).unwrap();
        println!("{} in {elapsed:?}", path.display());
    }

    // The idle animation over one round, for a look at how it moves
    let frames = out.join("idle");
    std::fs::create_dir_all(&frames).unwrap();
    for frame in 0..12 {
        let pose = HytalePose {
            time: frame as f64 * 0.3,
            ..HytalePose::default()
        };
        let image = render_hytale_3d(&character, width / 2, height / 2, 18.0, 6.0, &pose, None, 1.0).unwrap();
        image.save(frames.join(format!("{frame:02}.png"))).unwrap();
    }
}
