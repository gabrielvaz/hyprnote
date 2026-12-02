use std::collections::VecDeque;

use image::{DynamicImage, RgbImage, RgbaImage, imageops::FilterType};

use crate::MeetingAccessibilityInspection;

// Unlocked fork: who a Teams call shows speaking, read from its window.
mod ocr;
mod speaking_tiles;
pub use speaking_tiles::*;

const SIGNATURE_WIDTH: u32 = 64;
const SIGNATURE_HEIGHT: u32 = 36;
const MAX_CAPTURE_WIDTH: u32 = 1920;
const JPEG_QUALITY: u8 = 80;
// Going back to an earlier slide should not save it again.
const MAX_REMEMBERED_FRAMES: usize = 200;
// Mean per-channel difference (0..1) on the downscaled colour signature.
const STABLE_FRAME_DISTANCE: f32 = 0.02;
const NEW_CONTENT_DISTANCE: f32 = 0.06;
// Same-template slides that only change text or swap a similarly bright
// colour have a low mean difference, so also count strongly changed cells.
const CHANGED_CELL_DIFFERENCE: u8 = 32;
const NEW_CONTENT_CHANGED_CELLS: f32 = 0.04;

#[derive(Debug, Clone, PartialEq)]
pub struct FrameSignature(Vec<u8>);

impl FrameSignature {
    pub fn of(image: &RgbaImage) -> Self {
        let rgb: RgbImage = DynamicImage::ImageRgba8(image.clone())
            .resize_exact(SIGNATURE_WIDTH, SIGNATURE_HEIGHT, FilterType::Triangle)
            .to_rgb8();
        Self(rgb.into_raw())
    }

    pub fn distance(&self, other: &Self) -> f32 {
        if self.0.len() != other.0.len() || self.0.is_empty() {
            return 1.0;
        }
        let total: u32 = self
            .0
            .iter()
            .zip(&other.0)
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum();
        total as f32 / (self.0.len() as f32 * 255.0)
    }

    // Only the inner area counts, so meeting chrome along the window edges
    // (auto-hiding toolbars, participant strips) does not look like a new slide.
    fn shows_new_content(&self, kept: &Self) -> bool {
        if self.0.len() != kept.0.len() || self.0.is_empty() {
            return true;
        }
        let (margin_x, margin_y) = (SIGNATURE_WIDTH / 8, SIGNATURE_HEIGHT / 8);
        let (mut cells, mut changed_cells, mut total_difference) = (0u32, 0u32, 0u32);
        for y in margin_y..SIGNATURE_HEIGHT - margin_y {
            for x in margin_x..SIGNATURE_WIDTH - margin_x {
                let start = ((y * SIGNATURE_WIDTH + x) * 3) as usize;
                let differences = self.0[start..start + 3]
                    .iter()
                    .zip(&kept.0[start..start + 3])
                    .map(|(a, b)| a.abs_diff(*b));
                let mut changed = false;
                for difference in differences {
                    total_difference += u32::from(difference);
                    changed |= difference >= CHANGED_CELL_DIFFERENCE;
                }
                cells += 1;
                changed_cells += u32::from(changed);
            }
        }
        let mean = total_difference as f32 / (cells as f32 * 3.0 * 255.0);
        mean >= NEW_CONTENT_DISTANCE
            || changed_cells as f32 / cells as f32 >= NEW_CONTENT_CHANGED_CELLS
    }
}

/// Keeps a frame once it has held still for two samples (skips live video and
/// slide transitions) and differs from every frame kept so far (a new slide).
#[derive(Debug, Default)]
pub struct ScreenShareSampler {
    previous: Option<FrameSignature>,
    kept: VecDeque<FrameSignature>,
    followed: Option<MeetingAccessibilityInspection>,
    /// Unlocked fork: our own share being followed, and how many samples in a row lost sight of it.
    own: Option<(MeetingAccessibilityInspection, u8)>,
    /// Unlocked fork: whether the last target was our own screen, to restart settling on a switch.
    last_was_own: Option<bool>,
}

/// Unlocked fork: what the automatic capture should sample next.
#[derive(Debug, Clone)]
pub enum ShareTarget {
    /// Someone else's share, shown in this meeting's window.
    Remote(MeetingAccessibilityInspection),
    /// Our own share: the display being presented.
    Own(MeetingAccessibilityInspection),
}

impl ShareTarget {
    pub fn inspection(&self) -> &MeetingAccessibilityInspection {
        match self {
            ShareTarget::Remote(inspection) | ShareTarget::Own(inspection) => inspection,
        }
    }

    pub fn is_own(&self) -> bool {
        matches!(self, ShareTarget::Own(_))
    }
}

/// Unlocked fork: samples in a row our own share may go unseen before capture stops. Teams and
/// Zoom redraw their toolbars, so one miss is tolerated; more would risk capturing the screen
/// after the presentation ended.
const OWN_SHARE_MISSES: u8 = 1;

impl ScreenShareSampler {
    /// Picks the meeting whose remote share should be captured. Zoom drops most
    /// of its accessibility tree (share label and Leave button included) while
    /// its controls auto-hide, so a share stays followed until the meeting is
    /// seen again without it or its window can no longer be captured.
    pub fn follow(
        &mut self,
        inspections: &[MeetingAccessibilityInspection],
    ) -> Option<MeetingAccessibilityInspection> {
        if let Some(sharing) = inspections
            .iter()
            .find(|inspection| inspection.remote_screen_share)
        {
            self.followed = Some(sharing.clone());
        } else if let Some(followed) = &self.followed
            && inspections
                .iter()
                .any(|inspection| inspection.pid == followed.pid && inspection.active_call)
        {
            self.followed = None;
        }
        self.followed.clone()
    }

    pub fn unfollow(&mut self) {
        self.followed = None;
        self.own = None;
    }

    /// Unlocked fork: the share to sample. Someone else's share always wins (`follow`); with
    /// `include_own`, our own share comes next, followed only while the meeting keeps showing it.
    pub fn follow_share(
        &mut self,
        inspections: &[MeetingAccessibilityInspection],
        include_own: bool,
    ) -> Option<ShareTarget> {
        let target = if let Some(remote) = self.follow(inspections) {
            self.own = None;
            Some(ShareTarget::Remote(remote))
        } else if include_own {
            self.follow_own(inspections).map(ShareTarget::Own)
        } else {
            self.own = None;
            None
        };
        let own = target.as_ref().map(ShareTarget::is_own);
        if own.is_some() && self.last_was_own.is_some() && own != self.last_was_own {
            // A frame of the other source must not count as this one settling.
            self.pause();
        }
        if own.is_some() {
            self.last_was_own = own;
        }
        target
    }

    fn follow_own(
        &mut self,
        inspections: &[MeetingAccessibilityInspection],
    ) -> Option<MeetingAccessibilityInspection> {
        if let Some(sharing) = inspections
            .iter()
            .find(|inspection| inspection.local_screen_share && !inspection.remote_screen_share)
        {
            self.own = Some((sharing.clone(), 0));
            return Some(sharing.clone());
        }
        let (followed, misses) = self.own.take()?;
        let call_without_share = inspections
            .iter()
            .any(|inspection| inspection.pid == followed.pid && inspection.active_call);
        if call_without_share || misses >= OWN_SHARE_MISSES {
            return None;
        }
        self.own = Some((followed.clone(), misses + 1));
        Some(followed)
    }

    pub fn observe(&mut self, signature: FrameSignature) -> bool {
        let stable = self
            .previous
            .as_ref()
            .is_some_and(|previous| previous.distance(&signature) <= STABLE_FRAME_DISTANCE);
        let new_content = self
            .kept
            .iter()
            .all(|kept| signature.shows_new_content(kept));
        let keep = stable && new_content;
        if keep {
            if self.kept.len() == MAX_REMEMBERED_FRAMES {
                self.kept.pop_front();
            }
            self.kept.push_back(signature.clone());
        }
        self.previous = Some(signature);
        keep
    }

    /// Forget the in-progress sample but remember kept frames so a share
    /// that pauses and resumes on the same slide is not captured twice.
    pub fn pause(&mut self) {
        self.previous = None;
    }
}

/// A top-level window as capture sees it, for picking the one that shows the meeting.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WindowCandidate {
    pub pid: u32,
    pub app_name: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// Stacking order: higher is nearer the front.
    pub z: i32,
    pub minimized: bool,
    /// Unlocked fork: top-left corner in global screen points.
    pub x: i32,
    pub y: i32,
}

impl WindowCandidate {
    fn center(&self) -> (f64, f64) {
        (
            f64::from(self.x) + f64::from(self.width) / 2.0,
            f64::from(self.y) + f64::from(self.height) / 2.0,
        )
    }
}

/// Which windows may hold the meeting: one process (what accessibility inspected), or every
/// window of an app by name, helper processes included ("Microsoft Teams WebView").
#[derive(Debug, Clone, Copy)]
pub enum WindowOwner<'a> {
    Pid(u32),
    AppName(&'a str),
}

impl WindowOwner<'_> {
    fn owns(self, window: &WindowCandidate) -> bool {
        match self {
            WindowOwner::Pid(pid) => window.pid == pid,
            WindowOwner::AppName(name) => {
                let name = name.trim().to_lowercase();
                let app = window.app_name.trim().to_lowercase();
                !name.is_empty()
                    && (app == name
                        || app
                            .strip_prefix(&name)
                            .is_some_and(|rest| rest.starts_with(' ')))
            }
        }
    }
}

// Panels, pills and toolbars (Anarlog's own companion is 76pt wide), not a meeting.
const MIN_MEETING_WINDOW_WIDTH: u32 = 200;
const MIN_MEETING_WINDOW_HEIGHT: u32 = 150;

/// The new Teams main window is titled "<section> | <context> | <org> | <account>", while a
/// call popped out into its own window is titled after the meeting.
const TEAMS_MAIN_WINDOW_SECTIONS: &[&str] = &[
    "activity",
    "chat",
    "teams",
    "calendar",
    "calls",
    "files",
    "onedrive",
    "apps",
    "copilot",
    "communities",
    "assignments",
    "planner",
    "approvals",
    "shifts",
    "people",
    "notifications",
    "settings",
    "help",
    "search",
];

const MEETING_TITLE_WORDS: &[&str] = &[
    "meet.google.com",
    "google meet",
    "meet -",
    "meet –",
    "zoom",
    "teams.microsoft.com",
    "teams.live.com",
    "microsoft teams",
    "meeting",
    "webex",
    "whereby",
    "jitsi",
    "huddle",
];

/// 2 for a title that names a meeting (a browser's Meet/Teams/Zoom tab), 1 for any other
/// titled window, 0 for an untitled window or an app's main window (Teams' Chat, Calendar…).
fn meeting_title_rank(title: &str) -> u8 {
    let title = title.trim().to_lowercase();
    if title.is_empty() {
        return 0;
    }
    let section = title.split(" | ").next().unwrap_or_default().trim();
    if title.contains(" | ") && TEAMS_MAIN_WINDOW_SECTIONS.contains(&section) {
        return 0;
    }
    if MEETING_TITLE_WORDS.iter().any(|word| title.contains(word)) {
        2
    } else {
        1
    }
}

/// The window to capture for a meeting: the inspected title when it matches, else a window
/// that looks like the call (not the app's main window), then the largest, then the frontmost.
pub fn choose_meeting_window(
    windows: &[WindowCandidate],
    owners: &[WindowOwner<'_>],
    expected_title: Option<&str>,
) -> Option<usize> {
    let expected_title = expected_title
        .map(str::trim)
        .filter(|title| !title.is_empty());
    windows
        .iter()
        .enumerate()
        .filter(|(_, window)| !window.minimized && window.width > 0 && window.height > 0)
        .filter(|(_, window)| owners.iter().any(|owner| owner.owns(window)))
        .max_by_key(|(_, window)| {
            let usable = window.width >= MIN_MEETING_WINDOW_WIDTH
                && window.height >= MIN_MEETING_WINDOW_HEIGHT;
            let title_match =
                expected_title.is_some_and(|expected| window.title.trim() == expected);
            let area = u64::from(window.width) * u64::from(window.height);
            (
                usable,
                title_match,
                meeting_title_rank(&window.title),
                area,
                window.z,
            )
        })
        .map(|(index, _)| index)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn capture_owned_window(
    owners: &[WindowOwner<'_>],
    window_title: Option<&str>,
) -> Result<RgbaImage, String> {
    let (windows, candidates) = window_candidates()?;
    let index = choose_meeting_window(&candidates, owners, window_title)
        .ok_or_else(|| "meeting window not found".to_string())?;
    windows[index]
        .capture_image()
        .map_err(|error| error.to_string())
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn capture_meeting_window(pid: i32, window_title: Option<&str>) -> Result<RgbaImage, String> {
    let pid = u32::try_from(pid).map_err(|_| "invalid meeting process id".to_string())?;
    capture_owned_window(&[WindowOwner::Pid(pid)], window_title)
}

/// Captures the meeting window of an app found by name, helpers included, for when
/// accessibility could not single out its process (Teams hides its call from accessibility
/// while it is not the front app).
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn capture_app_meeting_window(app_name: &str) -> Result<RgbaImage, String> {
    capture_owned_window(&[WindowOwner::AppName(app_name)], None)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn capture_meeting_window(_pid: i32, _window_title: Option<&str>) -> Result<RgbaImage, String> {
    Err("screen share capture is not supported on this platform".to_string())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn capture_app_meeting_window(_app_name: &str) -> Result<RgbaImage, String> {
    Err("screen share capture is not supported on this platform".to_string())
}

/// Unlocked fork: a display as capture sees it, in global screen points.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DisplayCandidate {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub primary: bool,
}

impl DisplayCandidate {
    fn contains(&self, (x, y): (f64, f64)) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// System surfaces that are never what is being presented.
const SYSTEM_WINDOW_OWNERS: &[&str] = &[
    "Window Server",
    "Dock",
    "WindowManager",
    "Control Center",
    "Notification Center",
    "SystemUIServer",
    "Spotlight",
];

/// Unlocked fork: the display we are presenting. A sharing toolbar or indicator sits on it, so
/// its position wins; else the display of the frontmost window that is not ours or the
/// meeting's (what the presenter is showing), then the primary display.
pub fn choose_presented_display(
    displays: &[DisplayCandidate],
    hint: Option<(f64, f64)>,
    windows: &[WindowCandidate],
    skip_pids: &[u32],
) -> Option<usize> {
    let containing =
        |point: (f64, f64)| displays.iter().position(|display| display.contains(point));
    if let Some(index) = hint.and_then(containing) {
        return Some(index);
    }
    let frontmost = windows
        .iter()
        .filter(|window| {
            !window.minimized
                && window.width >= MIN_MEETING_WINDOW_WIDTH
                && window.height >= MIN_MEETING_WINDOW_HEIGHT
                && !skip_pids.contains(&window.pid)
                && !SYSTEM_WINDOW_OWNERS.contains(&window.app_name.trim())
        })
        .max_by_key(|window| window.z);
    frontmost
        .and_then(|window| containing(window.center()))
        .or_else(|| displays.iter().position(|display| display.primary))
        .or_else(|| (!displays.is_empty()).then_some(0))
}

/// Unlocked fork: a meeting app's own sharing toolbar, found by its window title, for when
/// accessibility cannot read it (Teams hides its UI from accessibility while it is not the front
/// app). Zoom names it "zoom share toolbar window"/"zoom share statusbar window"; Teams calls it
/// the "Sharing control bar".
pub fn own_share_toolbar(windows: &[WindowCandidate]) -> Option<(crate::MeetingPlatform, usize)> {
    const TOOLBARS: &[(&str, crate::MeetingPlatform, &[&str])] = &[
        (
            "zoom.us",
            crate::MeetingPlatform::Zoom,
            &["share toolbar", "share statusbar"],
        ),
        (
            "Microsoft Teams",
            crate::MeetingPlatform::MicrosoftTeams,
            &["sharing control bar", "sharing toolbar"],
        ),
    ];
    windows.iter().enumerate().find_map(|(index, window)| {
        let title = window.title.trim().to_lowercase();
        TOOLBARS
            .iter()
            .find(|(app, _, titles)| {
                WindowOwner::AppName(app).owns(window)
                    && titles.iter().any(|part| title.contains(part))
            })
            .map(|(_, platform, _)| (platform.clone(), index))
    })
}

/// Unlocked fork: marks the meeting whose sharing toolbar `own_share_toolbar` found as presenting
/// (or adds one), unless accessibility already saw our share.
pub fn mark_own_share_toolbar(
    inspections: &mut Vec<MeetingAccessibilityInspection>,
    windows: &[WindowCandidate],
) {
    if inspections
        .iter()
        .any(|inspection| inspection.local_screen_share)
    {
        return;
    }
    let Some((platform, index)) = own_share_toolbar(windows) else {
        return;
    };
    let window = &windows[index];
    let bounds = crate::AxRect {
        x: f64::from(window.x),
        y: f64::from(window.y),
        width: f64::from(window.width),
        height: f64::from(window.height),
    };
    let owner = inspections.iter_mut().find(|inspection| {
        u32::try_from(inspection.pid).is_ok_and(|pid| pid == window.pid)
            || (inspection.platform == platform
                && WindowOwner::AppName(&inspection.app.name).owns(window))
    });
    match owner {
        Some(inspection) => {
            inspection.local_screen_share = true;
            inspection.local_share_bounds.get_or_insert(bounds);
        }
        None => inspections.push(MeetingAccessibilityInspection {
            active_call: false,
            app: crate::MeetingApp {
                id: String::new(),
                name: window.app_name.clone(),
            },
            pid: i32::try_from(window.pid).unwrap_or(0),
            platform,
            surface: crate::MeetingSurface::Native,
            accessibility_trusted: false,
            window_title: None,
            remote_screen_share: false,
            local_screen_share: true,
            local_share_bounds: Some(bounds),
            warnings: Vec::new(),
        }),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn window_candidates() -> Result<(Vec<xcap::Window>, Vec<WindowCandidate>), String> {
    let windows = xcap::Window::all().map_err(|error| error.to_string())?;
    let candidates = windows
        .iter()
        .map(|window| WindowCandidate {
            pid: window.pid().unwrap_or(0),
            app_name: window.app_name().unwrap_or_default(),
            title: window.title().unwrap_or_default(),
            width: window.width().unwrap_or(0),
            height: window.height().unwrap_or(0),
            z: window.z().unwrap_or(0),
            minimized: window.is_minimized().unwrap_or(false),
            x: window.x().unwrap_or(0),
            y: window.y().unwrap_or(0),
        })
        .collect();
    Ok((windows, candidates))
}

/// The windows on screen now, for picking what to capture. One window-list read on macOS
/// (xcap re-reads the whole list for every property of every window).
#[cfg(target_os = "macos")]
fn on_screen_windows() -> Vec<WindowCandidate> {
    macos::window_list()
}

#[cfg(target_os = "windows")]
fn on_screen_windows() -> Vec<WindowCandidate> {
    window_candidates()
        .map(|(_, candidates)| candidates)
        .unwrap_or_default()
}

/// Unlocked fork: `mark_own_share_toolbar` against the windows on screen now.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn mark_own_share_toolbar_on_screen(inspections: &mut Vec<MeetingAccessibilityInspection>) {
    mark_own_share_toolbar(inspections, &on_screen_windows());
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn mark_own_share_toolbar_on_screen(_inspections: &mut Vec<MeetingAccessibilityInspection>) {}

/// Unlocked fork: captures the display we are presenting from `inspection`, leaving out
/// Anarlog's own windows (the meeting companion, note windows).
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn capture_presented_screen(
    inspection: &MeetingAccessibilityInspection,
) -> Result<RgbaImage, String> {
    let monitors = xcap::Monitor::all().map_err(|error| error.to_string())?;
    let displays: Vec<DisplayCandidate> = monitors
        .iter()
        .map(|monitor| DisplayCandidate {
            x: f64::from(monitor.x().unwrap_or(0)),
            y: f64::from(monitor.y().unwrap_or(0)),
            width: f64::from(monitor.width().unwrap_or(0)),
            height: f64::from(monitor.height().unwrap_or(0)),
            primary: monitor.is_primary().unwrap_or(false),
        })
        .collect();
    let candidates = on_screen_windows();
    let own = std::process::id();
    let mut skip = vec![own];
    skip.extend(u32::try_from(inspection.pid).ok());
    let hint = inspection.local_share_bounds.as_ref().map(|bounds| {
        (
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        )
    });
    let index = choose_presented_display(&displays, hint, &candidates, &skip)
        .ok_or_else(|| "no display found".to_string())?;
    #[cfg(target_os = "macos")]
    {
        let display = &displays[index];
        macos::capture_region_without_process(display, own)
    }
    #[cfg(target_os = "windows")]
    {
        // Anarlog's floating windows are already excluded from capture (`WDA_EXCLUDEFROMCAPTURE`).
        monitors[index]
            .capture_image()
            .map_err(|error| error.to_string())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn capture_presented_screen(
    _inspection: &MeetingAccessibilityInspection,
) -> Result<RgbaImage, String> {
    Err("screen share capture is not supported on this platform".to_string())
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    use image::RgbaImage;
    use objc2_core_foundation::{
        CFArray, CFDictionary, CFNumber, CFNumberType, CFString, CGPoint, CGRect, CGSize,
    };
    // The same CoreGraphics capture xcap uses; ScreenCaptureKit has no synchronous equivalent.
    #[allow(deprecated)]
    use objc2_core_graphics::CGWindowListCreateImageFromArray;
    use objc2_core_graphics::{
        CGDataProvider, CGImage, CGRectMakeWithDictionaryRepresentation, CGWindowImageOption,
        CGWindowListCopyWindowInfo, CGWindowListOption,
    };

    use super::{DisplayCandidate, WindowCandidate};

    fn number(dictionary: &CFDictionary, key: &str) -> Option<i64> {
        let key = CFString::from_str(key);
        // SAFETY: window-list dictionaries map CFString keys to CF values.
        let value = unsafe { dictionary.value((&*key as *const CFString).cast()) };
        if value.is_null() {
            return None;
        }
        let mut out: i64 = 0;
        // SAFETY: kCGWindowNumber and kCGWindowOwnerPID hold CFNumbers.
        let read = unsafe {
            (*value.cast::<CFNumber>())
                .value(CFNumberType::SInt64Type, (&mut out as *mut i64).cast())
        };
        read.then_some(out)
    }

    fn string(dictionary: &CFDictionary, key: &str) -> Option<String> {
        let key = CFString::from_str(key);
        // SAFETY: as in `number`.
        let value = unsafe { dictionary.value((&*key as *const CFString).cast()) };
        // SAFETY: kCGWindowOwnerName and kCGWindowName hold CFStrings.
        (!value.is_null()).then(|| unsafe { (*value.cast::<CFString>()).to_string() })
    }

    fn bounds(dictionary: &CFDictionary) -> Option<CGRect> {
        let key = CFString::from_str("kCGWindowBounds");
        // SAFETY: as in `number`.
        let value = unsafe { dictionary.value((&*key as *const CFString).cast()) };
        if value.is_null() {
            return None;
        }
        let mut rect = CGRect::default();
        // SAFETY: kCGWindowBounds holds a CGRect dictionary representation.
        let read = unsafe {
            CGRectMakeWithDictionaryRepresentation(Some(&*value.cast::<CFDictionary>()), &mut rect)
        };
        read.then_some(rect)
    }

    /// Every on-screen window, front first, from one `CGWindowListCopyWindowInfo` call.
    pub(super) fn window_list() -> Vec<WindowCandidate> {
        let Some(list) = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            0,
        ) else {
            return Vec::new();
        };
        let count = list.count();
        (0..count)
            .filter_map(|index| {
                // SAFETY: index is in bounds; the list holds CFDictionaries.
                let dictionary = unsafe { list.value_at_index(index) }.cast::<CFDictionary>();
                // SAFETY: non-null and owned by `list`.
                let dictionary = unsafe { dictionary.as_ref() }?;
                let frame = bounds(dictionary)?;
                Some(WindowCandidate {
                    pid: u32::try_from(number(dictionary, "kCGWindowOwnerPID")?).ok()?,
                    app_name: string(dictionary, "kCGWindowOwnerName").unwrap_or_default(),
                    title: string(dictionary, "kCGWindowName").unwrap_or_default(),
                    width: frame.size.width.max(0.0) as u32,
                    height: frame.size.height.max(0.0) as u32,
                    z: i32::try_from(count - index).unwrap_or(i32::MAX),
                    minimized: false,
                    x: frame.origin.x as i32,
                    y: frame.origin.y as i32,
                })
            })
            .collect()
    }

    /// Composites every on-screen window except `excluded_pid`'s over `display`, desktop
    /// included, so the meeting companion and note windows stay out of the picture.
    pub(super) fn capture_region_without_process(
        display: &DisplayCandidate,
        excluded_pid: u32,
    ) -> Result<RgbaImage, String> {
        let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, 0)
            .ok_or_else(|| "window list unavailable".to_string())?;
        let mut ids: Vec<*const c_void> = Vec::new();
        for index in 0..list.count() {
            // SAFETY: index is in bounds; the list holds CFDictionaries.
            let dictionary = unsafe { list.value_at_index(index) }.cast::<CFDictionary>();
            if dictionary.is_null() {
                continue;
            }
            // SAFETY: non-null and owned by `list`, which outlives this borrow.
            let dictionary = unsafe { &*dictionary };
            let (Some(id), Some(pid)) = (
                number(dictionary, "kCGWindowNumber"),
                number(dictionary, "kCGWindowOwnerPID"),
            ) else {
                continue;
            };
            if pid != i64::from(excluded_pid) {
                // CGWindowListCreateImageFromArray takes raw CGWindowIDs, not CFNumbers.
                ids.push(id as usize as *const c_void);
            }
        }
        if ids.is_empty() {
            return Err("no windows to capture".to_string());
        }
        // SAFETY: `ids` outlives the call; null callbacks store the raw values as they are.
        let array =
            unsafe { CFArray::new(None, ids.as_mut_ptr(), ids.len() as isize, std::ptr::null()) }
                .ok_or_else(|| "window array unavailable".to_string())?;
        let rect = CGRect {
            origin: CGPoint {
                x: display.x,
                y: display.y,
            },
            size: CGSize {
                width: display.width,
                height: display.height,
            },
        };
        // SAFETY: `array` holds CGWindowIDs as the API expects.
        #[allow(deprecated)]
        let image =
            unsafe { CGWindowListCreateImageFromArray(rect, &array, CGWindowImageOption::Default) }
                .ok_or_else(|| "screen capture failed".to_string())?;
        // As xcap's macOS `capture`: BGRA rows, possibly padded.
        let width = CGImage::width(Some(&image));
        let height = CGImage::height(Some(&image));
        let bytes_per_row = CGImage::bytes_per_row(Some(&image));
        let provider = CGImage::data_provider(Some(&image));
        let data = CGDataProvider::data(provider.as_deref())
            .ok_or_else(|| "failed to read the captured image".to_string())?
            .to_vec();
        if width == 0 || height == 0 || bytes_per_row < width * 4 {
            return Err("captured image is empty".to_string());
        }
        let mut buffer = Vec::with_capacity(width * height * 4);
        for row in data.chunks_exact(bytes_per_row).take(height) {
            buffer.extend_from_slice(&row[..width * 4]);
        }
        for bgra in buffer.chunks_exact_mut(4) {
            bgra.swap(0, 2);
        }
        RgbaImage::from_raw(width as u32, height as u32, buffer)
            .ok_or_else(|| "captured image has an unexpected size".to_string())
    }
}

pub fn encode_capture_jpeg(image: &RgbaImage) -> Result<(Vec<u8>, u32, u32), String> {
    let mut image = DynamicImage::ImageRgba8(image.clone());
    if image.width() > MAX_CAPTURE_WIDTH {
        image = image.resize(MAX_CAPTURE_WIDTH, u32::MAX, FilterType::Triangle);
    }
    let rgb = image.to_rgb8();
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, JPEG_QUALITY)
        .encode_image(&rgb)
        .map_err(|error| error.to_string())?;
    Ok((bytes, rgb.width(), rgb.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(pid: u32, app: &str, title: &str, size: (u32, u32), z: i32) -> WindowCandidate {
        WindowCandidate {
            pid,
            app_name: app.into(),
            title: title.into(),
            width: size.0,
            height: size.1,
            z,
            minimized: false,
            x: 0,
            y: 0,
        }
    }

    #[test]
    fn prefers_the_teams_call_window_over_its_main_window() {
        // As the probe saw new Teams during a call: same size, the call window in front.
        let windows = [
            window(
                2441,
                "Microsoft Teams",
                "Weekly 1:1 | Org | me@example.com",
                (1680, 930),
                17,
            ),
            window(
                2441,
                "Microsoft Teams",
                "Chat | Project | Org | me@example.com",
                (1680, 930),
                11,
            ),
        ];
        let owners = [WindowOwner::Pid(2441)];
        assert_eq!(choose_meeting_window(&windows, &owners, None), Some(0));
        // Whatever the stacking order, the main window loses.
        let reversed = [windows[1].clone(), windows[0].clone()];
        assert_eq!(choose_meeting_window(&reversed, &owners, None), Some(1));
    }

    #[test]
    fn an_inspected_title_wins() {
        let windows = [
            window(7, "Google Chrome", "Docs", (1800, 1100), 5),
            window(7, "Google Chrome", "Meet - abc-defg-hij", (1200, 800), 3),
        ];
        let owners = [WindowOwner::Pid(7)];
        assert_eq!(
            choose_meeting_window(&windows, &owners, Some("Docs")),
            Some(0)
        );
    }

    #[test]
    fn prefers_a_browser_window_on_a_meeting_tab() {
        let windows = [
            window(7, "Google Chrome", "Product review", (1800, 1130), 19),
            window(
                7,
                "Google Chrome",
                "Meet - abc-defg-hij - Google Chrome",
                (1200, 800),
                3,
            ),
        ];
        assert_eq!(
            choose_meeting_window(&windows, &[WindowOwner::Pid(7)], None),
            Some(1)
        );
    }

    #[test]
    fn matches_helper_processes_by_app_name_and_skips_small_and_minimized_windows() {
        let mut minimized = window(3, "Microsoft Teams", "Weekly | Org", (1680, 930), 9);
        minimized.minimized = true;
        let windows = [
            window(1, "Anarlog", "", (76, 209), 20),
            window(
                2,
                "Microsoft Teams WebView",
                "Weekly 1:1 | Org",
                (1280, 720),
                4,
            ),
            minimized,
            window(4, "Microsoft Teams Classic Helper Tool", "", (40, 40), 30),
            window(5, "Microsoft Teamsy", "Other", (1900, 1000), 1),
        ];
        let owners = [WindowOwner::AppName("Microsoft Teams")];
        assert_eq!(choose_meeting_window(&windows, &owners, None), Some(1));
        assert_eq!(
            choose_meeting_window(&windows, &[WindowOwner::AppName("Zoom")], None),
            None
        );
    }

    #[test]
    fn a_small_window_is_still_better_than_none() {
        let windows = [window(9, "zoom.us", "Zoom Meeting", (180, 120), 2)];
        assert_eq!(
            choose_meeting_window(&windows, &[WindowOwner::Pid(9)], None),
            Some(0)
        );
    }

    #[test]
    fn ranks_titles() {
        assert_eq!(meeting_title_rank(""), 0);
        assert_eq!(
            meeting_title_rank("Calendar | Calendar | Org | me@example.com"),
            0
        );
        assert_eq!(meeting_title_rank("Weekly 1:1 | Org | me@example.com"), 1);
        assert_eq!(meeting_title_rank("Zoom Meeting"), 2);
        assert_eq!(meeting_title_rank("Meet - abc-defg-hij"), 2);
    }

    fn slide(shade: u8) -> RgbaImage {
        RgbaImage::from_fn(320, 180, |x, _| {
            if x < 160 {
                image::Rgba([shade, shade, shade, 255])
            } else {
                image::Rgba([255 - shade, 255 - shade, 255 - shade, 255])
            }
        })
    }

    #[test]
    fn keeps_each_slide_once_after_it_settles() {
        let mut sampler = ScreenShareSampler::default();
        let first = FrameSignature::of(&slide(20));
        let second = FrameSignature::of(&slide(200));

        assert!(!sampler.observe(first.clone()), "first sample is unsettled");
        assert!(sampler.observe(first.clone()), "settled slide is kept");
        assert!(!sampler.observe(first.clone()), "same slide is not re-kept");
        assert!(!sampler.observe(second.clone()), "transition is unsettled");
        assert!(sampler.observe(second.clone()), "next slide is kept");

        sampler.pause();
        assert!(!sampler.observe(second.clone()));
        assert!(
            !sampler.observe(second),
            "resuming on the same slide is not re-kept"
        );
    }

    fn template_slide(background: [u8; 3], text_rows: std::ops::Range<u32>) -> RgbaImage {
        RgbaImage::from_fn(320, 180, |x, y| {
            if (20..300).contains(&x) && text_rows.contains(&y) {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([background[0], background[1], background[2], 255])
            }
        })
    }

    fn keeps_after_settling(sampler: &mut ScreenShareSampler, image: &RgbaImage) -> bool {
        let signature = FrameSignature::of(image);
        sampler.observe(signature.clone());
        sampler.observe(signature)
    }

    #[test]
    fn keeps_similar_looking_slides_from_one_deck() {
        let mut sampler = ScreenShareSampler::default();
        assert!(keeps_after_settling(
            &mut sampler,
            &template_slide([0xac, 0x24, 0x1a], 20..40)
        ));
        assert!(
            keeps_after_settling(&mut sampler, &template_slide([0x58, 0x21, 0x8f], 20..40)),
            "equally bright background in another colour"
        );
        assert!(
            keeps_after_settling(&mut sampler, &template_slide([0x58, 0x21, 0x8f], 60..80)),
            "same template with only the text moved"
        );
        assert!(
            !keeps_after_settling(&mut sampler, &template_slide([0xac, 0x24, 0x1a], 20..40)),
            "going back to an earlier slide"
        );
    }

    #[test]
    fn ignores_meeting_chrome_along_the_window_edges() {
        for background in [[0xac, 0x24, 0x1a], [0xff, 0xff, 0xff]] {
            let slide = template_slide(background, 60..80);
            let mut with_chrome = slide.clone();
            for (x, y, pixel) in with_chrome.enumerate_pixels_mut() {
                if y >= 160 || (x >= 260 && y < 40) {
                    *pixel = image::Rgba([30, 30, 30, 255]);
                }
            }

            let mut sampler = ScreenShareSampler::default();
            assert!(keeps_after_settling(&mut sampler, &slide));
            assert!(!keeps_after_settling(&mut sampler, &with_chrome));
            assert!(!keeps_after_settling(&mut sampler, &slide));
        }
    }

    fn inspection(
        pid: i32,
        active_call: bool,
        remote_screen_share: bool,
    ) -> MeetingAccessibilityInspection {
        MeetingAccessibilityInspection {
            active_call,
            app: crate::MeetingApp {
                id: "us.zoom.xos".to_string(),
                name: "zoom.us".to_string(),
            },
            pid,
            platform: crate::MeetingPlatform::Zoom,
            surface: crate::MeetingSurface::Native,
            accessibility_trusted: true,
            window_title: Some("Zoom Meeting".to_string()),
            remote_screen_share,
            local_screen_share: false,
            local_share_bounds: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn follows_a_share_while_the_meeting_hides_its_controls() {
        let mut sampler = ScreenShareSampler::default();
        assert!(sampler.follow(&[inspection(7, false, false)]).is_none());
        assert_eq!(
            sampler.follow(&[inspection(7, true, true)]).map(|i| i.pid),
            Some(7)
        );
        assert_eq!(
            sampler
                .follow(&[inspection(7, false, false)])
                .map(|i| i.pid),
            Some(7),
            "controls hidden: keep following"
        );
        assert!(
            sampler.follow(&[inspection(7, true, false)]).is_none(),
            "visible meeting without a share ends it"
        );
        assert!(sampler.follow(&[]).is_none());
    }

    fn presenting(pid: i32, active_call: bool) -> MeetingAccessibilityInspection {
        let mut inspection = inspection(pid, active_call, false);
        inspection.local_screen_share = true;
        inspection
    }

    fn own_pid(target: Option<ShareTarget>) -> Option<(bool, i32)> {
        target.map(|target| (target.is_own(), target.inspection().pid))
    }

    #[test]
    fn own_share_is_followed_only_when_asked_and_while_it_shows() {
        let mut sampler = ScreenShareSampler::default();
        assert_eq!(
            own_pid(sampler.follow_share(&[presenting(7, true)], false)),
            None
        );
        assert_eq!(
            own_pid(sampler.follow_share(&[presenting(7, true)], true)),
            Some((true, 7))
        );
        // One sample without the toolbar is tolerated…
        assert_eq!(
            own_pid(sampler.follow_share(&[inspection(7, false, false)], true)),
            Some((true, 7))
        );
        // …two are not: the screen must not be captured after the presentation ended.
        assert_eq!(
            own_pid(sampler.follow_share(&[inspection(7, false, false)], true)),
            None
        );

        // The meeting seen in a call without our share ends it at once.
        assert!(sampler.follow_share(&[presenting(7, true)], true).is_some());
        assert_eq!(
            own_pid(sampler.follow_share(&[inspection(7, true, false)], true)),
            None
        );

        // Turning the setting off stops it too.
        assert!(sampler.follow_share(&[presenting(7, true)], true).is_some());
        assert_eq!(
            own_pid(sampler.follow_share(&[presenting(7, true)], false)),
            None
        );
        assert_eq!(own_pid(sampler.follow_share(&[], true)), None);
    }

    #[test]
    fn someone_elses_share_wins_over_ours() {
        let mut sampler = ScreenShareSampler::default();
        let mut both = inspection(7, true, true);
        both.local_screen_share = true;
        assert_eq!(
            own_pid(sampler.follow_share(&[presenting(9, true), both], true)),
            Some((false, 7))
        );
        // A remote share in one app and ours in another: still the remote one.
        assert_eq!(
            own_pid(sampler.follow_share(&[presenting(9, true), inspection(7, true, true)], true)),
            Some((false, 7))
        );
        // Once it ends, our share is picked up.
        assert_eq!(
            own_pid(sampler.follow_share(&[presenting(9, true), inspection(7, true, false)], true)),
            Some((true, 9))
        );
    }

    #[test]
    fn switching_source_restarts_settling_but_keeps_deduplication() {
        let mut sampler = ScreenShareSampler::default();
        let frame = FrameSignature::of(&slide(20));
        assert!(
            sampler
                .follow_share(&[inspection(7, true, true)], true)
                .is_some()
        );
        assert!(!sampler.observe(frame.clone()));
        // The remote share ends and ours starts showing a new slide.
        assert!(
            sampler
                .follow_share(&[presenting(9, true), inspection(7, true, false)], true)
                .is_some_and(|target| target.is_own())
        );
        let ours = FrameSignature::of(&slide(200));
        assert!(!sampler.observe(ours.clone()), "a switch is unsettled");
        assert!(sampler.observe(ours.clone()), "then kept once it holds");
        assert!(sampler.follow_share(&[presenting(9, true)], true).is_some());
        assert!(!sampler.observe(ours), "the same slide is not kept twice");
    }

    fn display(x: f64, width: f64, primary: bool) -> DisplayCandidate {
        DisplayCandidate {
            x,
            y: 0.0,
            width,
            height: 1080.0,
            primary,
        }
    }

    fn placed(pid: u32, app: &str, x: i32, size: (u32, u32), z: i32) -> WindowCandidate {
        let mut candidate = window(pid, app, "", size, z);
        candidate.x = x;
        candidate
    }

    #[test]
    fn picks_the_presented_display() {
        let displays = [display(0.0, 1728.0, true), display(1728.0, 2560.0, false)];
        let windows = [
            placed(1, "Anarlog", 100, (400, 300), 30),
            placed(2, "Microsoft Teams", 200, (900, 600), 25),
            placed(3, "Microsoft PowerPoint", 1800, (2400, 1000), 20),
            placed(4, "Dock", 0, (1728, 1080), 40),
            placed(5, "Finder", 100, (800, 600), 10),
        ];
        // The sharing toolbar's position wins.
        assert_eq!(
            choose_presented_display(&displays, Some((100.0, 20.0)), &windows, &[1, 2]),
            Some(0)
        );
        // Else the frontmost window that is not ours, the meeting's or the system's.
        assert_eq!(
            choose_presented_display(&displays, None, &windows, &[1, 2]),
            Some(1)
        );
        // A toolbar off every display falls back the same way.
        assert_eq!(
            choose_presented_display(&displays, Some((-500.0, 0.0)), &windows, &[1, 2]),
            Some(1)
        );
        // Then the primary display.
        assert_eq!(
            choose_presented_display(&displays, None, &windows[..2], &[1, 2]),
            Some(0)
        );
        assert_eq!(choose_presented_display(&[], None, &windows, &[]), None);
    }

    #[test]
    fn finds_sharing_toolbars_by_window_title() {
        let mut zoom = window(40, "zoom.us", "zoom share toolbar window", (400, 60), 30);
        zoom.x = 1900;
        let windows = [window(40, "zoom.us", "Zoom Meeting", (1200, 800), 3), zoom];
        assert_eq!(
            own_share_toolbar(&windows),
            Some((crate::MeetingPlatform::Zoom, 1))
        );
        let teams = [window(
            51,
            "Microsoft Teams WebView",
            "Sharing control bar | Microsoft Teams",
            (500, 50),
            9,
        )];
        assert_eq!(
            own_share_toolbar(&teams),
            Some((crate::MeetingPlatform::MicrosoftTeams, 0))
        );
        // Another app with the same words is not a meeting toolbar.
        let other = [window(9, "Notes", "share toolbar ideas", (500, 400), 1)];
        assert_eq!(own_share_toolbar(&other), None);

        // The toolbar marks the meeting that owns it…
        let mut inspections = vec![inspection(40, false, false)];
        mark_own_share_toolbar(&mut inspections, &windows);
        assert!(inspections[0].local_screen_share);
        assert_eq!(
            inspections[0]
                .local_share_bounds
                .as_ref()
                .map(|bounds| bounds.x),
            Some(1900.0)
        );
        // …or stands in for one accessibility could not see.
        let mut inspections = Vec::new();
        mark_own_share_toolbar(&mut inspections, &teams);
        assert_eq!(inspections.len(), 1);
        assert_eq!(
            inspections[0].platform,
            crate::MeetingPlatform::MicrosoftTeams
        );
        assert!(inspections[0].local_screen_share);
        // Nothing to add without a toolbar.
        let mut inspections = vec![inspection(40, true, false)];
        mark_own_share_toolbar(&mut inspections, &other);
        assert!(!inspections[0].local_screen_share);
    }

    #[test]
    fn skips_frames_that_never_settle() {
        let mut sampler = ScreenShareSampler::default();
        for shade in [0, 120, 240, 60, 180] {
            assert!(!sampler.observe(FrameSignature::of(&slide(shade))));
        }
    }

    #[test]
    fn encodes_downscaled_jpeg() {
        let wide = RgbaImage::from_pixel(3840, 2160, image::Rgba([10, 20, 30, 255]));
        let (bytes, width, height) = encode_capture_jpeg(&wide).unwrap();
        assert_eq!((width, height), (1920, 1080));
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
    }
}
