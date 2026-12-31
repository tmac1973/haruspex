//! Which GPU WebKitGTK draws on, when a computer has more than one.
//!
//! The app turns WebKit's DMA-BUF renderer off (`main.rs`), since it leaves
//! the window blank on some drivers. Without it WebKit's web process asks
//! Mesa for a display of no particular screen, and Mesa hands it whichever
//! GPU it lists first. On a desktop whose processor has graphics of its own
//! that can be the processor's: a three.js page in a Code preview window ran
//! at 10 fps on a Radeon 610M with an RX 9070 XT beside it, and at 64 fps on
//! the card.
//!
//! `DRI_PRIME` names the GPU Mesa should use. [`use_display_gpu`] sets it to
//! the one the monitors are plugged into, which is the one a browser uses.
//! It has to stay set while the app runs, as each window may start a web
//! process of its own, so [`chosen`] lets the app's other children (terminals,
//! commands, sidecars) be started without it.

use std::path::Path;
use std::sync::OnceLock;

pub const DRI_PRIME: &str = "DRI_PRIME";

/// Kernel drivers whose GPUs Mesa draws on. NVIDIA's own driver brings its
/// own libraries, which don't read `DRI_PRIME`.
const MESA_DRIVERS: [&str; 5] = ["amdgpu", "radeon", "i915", "xe", "nouveau"];

static CHOSEN: OnceLock<String> = OnceLock::new();

/// Point Mesa at the GPU that drives the display. `main` calls it before any
/// thread starts (`set_var` is not thread-safe). Does nothing with one GPU,
/// with monitors on two of them, or when `DRI_PRIME` is already set.
pub fn use_display_gpu() {
    let Some(gpu) = display_gpu_in(Path::new("/sys/class/drm")) else {
        return;
    };
    match std::env::var_os(DRI_PRIME) {
        None => std::env::set_var(DRI_PRIME, &gpu),
        // Ours: an update or a restore restarted the app, which passed it on.
        Some(set) if set == gpu.as_str() => {}
        Some(_) => return,
    }
    let _ = CHOSEN.set(gpu);
}

/// The value [`use_display_gpu`] gave `DRI_PRIME`, if it did.
pub fn chosen() -> Option<&'static str> {
    CHOSEN.get().map(String::as_str)
}

struct Gpu {
    /// As `DRI_PRIME` takes it: `pci-0000_03_00_0`.
    tag: String,
    mesa: bool,
    connected: bool,
}

/// The one GPU under `drm` (`/sys/class/drm`) with a monitor connected, when
/// there are others and Mesa drives it.
fn display_gpu_in(drm: &Path) -> Option<String> {
    let names: Vec<String> = std::fs::read_dir(drm)
        .ok()?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    let gpus: Vec<Gpu> = names.iter().filter_map(|n| gpu(drm, n, &names)).collect();
    if gpus.len() < 2 {
        return None;
    }
    let mut lit = gpus.into_iter().filter(|g| g.connected);
    match (lit.next(), lit.next()) {
        (Some(only), None) if only.mesa => Some(only.tag),
        _ => None,
    }
}

/// The GPU behind `card` (`card0`), or None for a connector (`card0-DP-1`)
/// and for a device that can't draw (no render node) or isn't on PCI.
fn gpu(drm: &Path, card: &str, names: &[String]) -> Option<Gpu> {
    let number = card.strip_prefix("card")?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let device = drm.join(card).join("device").canonicalize().ok()?;
    let tag = pci_tag(device.file_name()?.to_str()?)?;
    let renders = std::fs::read_dir(device.join("drm"))
        .ok()?
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("renderD"));
    if !renders {
        return None;
    }
    let mesa = std::fs::read_link(device.join("driver")).is_ok_and(|driver| {
        driver
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| MESA_DRIVERS.contains(&n))
    });
    let connector = format!("{card}-");
    let connected = names.iter().any(|n| {
        n.starts_with(&connector)
            && std::fs::read_to_string(drm.join(n).join("status"))
                .is_ok_and(|s| s.trim() == "connected")
    });
    Some(Gpu {
        tag,
        mesa,
        connected,
    })
}

/// `0000:03:00.0` as `DRI_PRIME` names it, or None for anything else.
fn pci_tag(address: &str) -> Option<String> {
    let (bus, function) = address.rsplit_once('.')?;
    let parts: Vec<&str> = bus.split(':').chain([function]).collect();
    let hex = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_hexdigit());
    (parts.len() == 4 && parts.iter().all(hex)).then(|| format!("pci-{}", parts.join("_")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    /// A `/sys/class/drm` of `(card, address, driver, connectors)`.
    type Card<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a str)]);

    fn pick(cards: &[Card]) -> Option<String> {
        let root = tempfile::tempdir().unwrap();
        let drm = root.path().join("drm");
        fs::create_dir(&drm).unwrap();
        for (card, address, driver, connectors) in cards {
            let device = root.path().join("devices").join(address);
            fs::create_dir_all(device.join("drm").join(format!("renderD-{card}"))).unwrap();
            let drivers = root.path().join("drivers").join(driver);
            fs::create_dir_all(&drivers).unwrap();
            symlink(&drivers, device.join("driver")).unwrap();
            fs::create_dir(drm.join(card)).unwrap();
            symlink(&device, drm.join(card).join("device")).unwrap();
            for (name, status) in *connectors {
                let connector = drm.join(format!("{card}-{name}"));
                fs::create_dir(&connector).unwrap();
                fs::write(connector.join("status"), format!("{status}\n")).unwrap();
            }
        }
        display_gpu_in(&drm)
    }

    const ON: &[(&str, &str)] = &[("DP-1", "connected"), ("Writeback-1", "unknown")];
    const OFF: &[(&str, &str)] = &[("HDMI-A-3", "disconnected")];

    #[test]
    fn the_gpu_with_the_monitors_is_picked_wherever_it_is_listed() {
        let card = ("card1", "0000:03:00.0", "amdgpu", ON);
        let integrated = ("card0", "0000:12:00.0", "amdgpu", OFF);
        let want = Some("pci-0000_03_00_0".to_string());
        assert_eq!(pick(&[card, integrated]), want);
        assert_eq!(pick(&[integrated, card]), want);
    }

    #[test]
    fn a_laptop_panel_on_the_integrated_gpu_keeps_it() {
        let panel: &[(&str, &str)] = &[("eDP-1", "connected")];
        assert_eq!(
            pick(&[
                ("card0", "0000:00:02.0", "i915", panel),
                ("card1", "0000:01:00.0", "nvidia", OFF),
            ]),
            Some("pci-0000_00_02_0".to_string())
        );
    }

    #[test]
    fn nothing_is_picked_when_there_is_no_choice_or_no_clear_one() {
        let one = ("card0", "0000:03:00.0", "amdgpu", ON);
        assert_eq!(pick(&[]), None);
        assert_eq!(pick(&[one]), None);
        // Monitors on both, and on neither.
        assert_eq!(pick(&[one, ("card1", "0000:12:00.0", "amdgpu", ON)]), None);
        assert_eq!(
            pick(&[
                ("card0", "0000:03:00.0", "amdgpu", OFF),
                ("card1", "0000:12:00.0", "amdgpu", OFF)
            ]),
            None
        );
        // NVIDIA's driver doesn't go through Mesa.
        assert_eq!(
            pick(&[
                ("card0", "0000:01:00.0", "nvidia", ON),
                ("card1", "0000:12:00.0", "amdgpu", OFF)
            ]),
            None
        );
    }

    #[test]
    fn card10_does_not_borrow_card1s_monitor() {
        assert_eq!(
            pick(&[
                ("card1", "0000:12:00.0", "amdgpu", OFF),
                ("card10", "0000:03:00.0", "amdgpu", ON)
            ]),
            Some("pci-0000_03_00_0".to_string())
        );
    }

    #[test]
    fn only_a_pci_address_makes_a_tag() {
        assert_eq!(pci_tag("0000:c1:00.0").as_deref(), Some("pci-0000_c1_00_0"));
        assert_eq!(pci_tag("vkms"), None);
        assert_eq!(pci_tag("fd4a0000.gpu"), None);
        assert_eq!(pci_tag("0000:03:00"), None);
    }
}
