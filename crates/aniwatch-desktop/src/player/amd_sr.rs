//! AMD AMF Video Super Resolution via the FFmpeg filter in mpv.
use std::time::{Duration, Instant};

use aniwatch_types::PlayerUpscaleMode;

// A compiled-in sr_amf filter does not imply a usable AMD runtime.
// Check every render node so hybrid systems can use a secondary Radeon.
#[cfg(target_os = "linux")]
fn has_radeon(drm: &std::path::Path) -> bool {
    let Ok(nodes) = std::fs::read_dir(drm) else {
        return false;
    };
    nodes.flatten().any(|node| {
        node.file_name().as_encoded_bytes().starts_with(b"renderD")
            && std::fs::read_to_string(node.path().join("device/vendor"))
                .is_ok_and(|vendor| vendor.trim().eq_ignore_ascii_case("0x1002"))
    })
}

#[cfg(target_os = "linux")]
pub(super) fn available() -> bool {
    if !has_radeon(std::path::Path::new("/sys/class/drm")) {
        return false;
    }
    // SAFETY: use the same fixed driver soname and native loader as FFmpeg.
    // The AMF runtime supports loading and unloading without creating a context.
    unsafe { libloading::Library::new("libamfrt64.so.1") }.is_ok()
}

#[cfg(windows)]
pub(super) fn available() -> bool {
    use libloading::os::windows::{Library, LOAD_LIBRARY_SEARCH_SYSTEM32};
    let dll = if cfg!(target_pointer_width = "64") {
        "amfrt64.dll"
    } else {
        "amfrt32.dll"
    };
    // SAFETY: only load the system driver, never a DLL from the working directory.
    // No AMF functions are called and no symbols outlive the library.
    unsafe { Library::load_with_flags(dll, LOAD_LIBRARY_SEARCH_SYSTEM32) }.is_ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn available() -> bool {
    false
}

// Preserve aspect ratio, double each dimension at most and never shrink the input.
// SR 1.0 accepts YUV video directly. SR 1.1 needs packed RGB on some FFmpeg builds.
pub(super) const FILTER: &str =
    "lavfi=[sr_amf=w='max(iw,trunc(min(iw*2,min(3840,2160*iw/ih))/2)*2)':h=-2:algorithm=sr1-0]";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Install,
    Disable,
}

/// Install only after playback starts. An unknown filter at startup can prevent
/// mpv from opening the file. A missing AMF runtime can fail even later, when the
/// first frame reaches the filter, so verify that the output actually grew.
pub(super) enum Probe {
    WaitingForVideo,
    Checking(Instant),
    Done,
}

impl Probe {
    pub(super) fn new(mode: PlayerUpscaleMode) -> Self {
        if mode == PlayerUpscaleMode::AmdVideoSr {
            Self::WaitingForVideo
        } else {
            Self::Done
        }
    }

    pub(super) fn poll(
        &mut self,
        input_w: u32,
        output_w: u32,
        stalled: bool,
        now: Instant,
    ) -> Option<Action> {
        if stalled || input_w == 0 || output_w == 0 {
            if let Self::Checking(start) = self {
                *start = now;
            }
            return None;
        }
        match *self {
            Self::WaitingForVideo if input_w < 3840 => {
                *self = Self::Checking(now);
                Some(Action::Install)
            }
            Self::Checking(_) if output_w > input_w => {
                *self = Self::Done;
                None
            }
            Self::Checking(start) if now.duration_since(start) < Duration::from_secs(2) => None,
            Self::WaitingForVideo | Self::Checking(_) => {
                *self = Self::Done;
                Some(Action::Disable)
            }
            Self::Done => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn only_amd_render_nodes_qualify_even_on_hybrid_systems() {
        let drm = tempfile::tempdir().unwrap();
        let add_device = |name: &str, vendor: &str| {
            let path = drm.path().join(name).join("device");
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("vendor"), vendor).unwrap();
        };
        add_device("renderD128", "0x10de\n");
        add_device("card1-DP-1", "0x1002\n");
        assert!(!has_radeon(drm.path()));
        add_device("renderD129", "0x1002\n");
        assert!(has_radeon(drm.path()));
    }

    #[test]
    fn waits_for_video_and_accepts_upscaled_frames() {
        let now = Instant::now();
        let mut probe = Probe::new(PlayerUpscaleMode::AmdVideoSr);
        assert_eq!(probe.poll(1280, 0, false, now), None);
        assert_eq!(probe.poll(1280, 1280, true, now), None);
        assert_eq!(probe.poll(1280, 1280, false, now), Some(Action::Install));
        assert_eq!(probe.poll(1280, 1280, false, now), None);
        assert_eq!(probe.poll(1280, 2560, false, now), None);
        assert!(matches!(probe, Probe::Done));
    }

    #[test]
    fn bypassed_filter_falls_back_once_and_other_modes_are_untouched() {
        let now = Instant::now();
        let mut probe = Probe::new(PlayerUpscaleMode::AmdVideoSr);
        assert_eq!(probe.poll(1920, 1920, false, now), Some(Action::Install));
        let later = now + Duration::from_secs(3);
        assert_eq!(probe.poll(1920, 1920, false, later), Some(Action::Disable));
        assert_eq!(probe.poll(1920, 1920, false, later), None);
        assert_eq!(
            Probe::new(PlayerUpscaleMode::AmdVideoSr).poll(3840, 3840, false, now),
            Some(Action::Disable)
        );
        assert_eq!(
            Probe::new(PlayerUpscaleMode::Anime4kQuality).poll(1280, 1280, false, now),
            None
        );
    }
}
