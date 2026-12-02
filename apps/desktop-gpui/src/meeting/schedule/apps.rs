//! Meeting apps as scheduling and capture see them: which apps hold the microphone, what
//! their windows show through accessibility, their chat and shared screen. The real adapter
//! reads `crates/detect` on one dedicated thread, like shipping's `plugins/detect` AX worker;
//! tests and the screenshot harness never install it.

use std::sync::{Arc, Mutex, mpsc};

use futures::{
    FutureExt,
    channel::oneshot,
    future::{BoxFuture, ready},
};
use gpui::{App, Global};

pub use anlg_detect::{
    MeetingAccessibilityInspection as Inspection, MeetingApp, MeetingCapturedChatMessage,
    MeetingChatCaptureResult as ChatCapture, MeetingChatDirection,
    MeetingChatSendResult as ChatSend, MeetingPlatform, MeetingSurface,
};

pub use crate::meeting::automation::apps::MicApp;

/// One `captureMeetingScreenShare` sample: a JPEG only for a new, settled frame.
#[derive(Clone, Debug, Default)]
pub struct ScreenShare {
    pub platform: Option<MeetingPlatform>,
    pub jpeg: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    /// Unlocked fork: the frame is the user's own presented screen, not someone else's share.
    pub own_screen: bool,
}

pub type Reply<T> = BoxFuture<'static, Result<T, String>>;

pub trait MeetingApps: Send + Sync {
    fn mic_apps(&self) -> Reply<Vec<MicApp>>;
    fn inspect(&self) -> Reply<Vec<Inspection>>;
    /// Posts into the meeting chat of an app that still holds the microphone.
    fn send_chat(&self, message: String, mic_app_ids: Vec<String>) -> Reply<ChatSend>;
    fn capture_chat(&self) -> Reply<ChatCapture>;
    /// Samples the shared screen. Unlocked fork: with `include_own`, the user's own screen too
    /// while a meeting shows them presenting (someone else's share still wins).
    fn capture_screen(&self, reset: bool, include_own: bool) -> Reply<ScreenShare>;
    /// Unlocked fork: the meeting companion's "Take snapshot". Captures the meeting app's
    /// window right now, whether or not someone is sharing a screen, and leaves the automatic
    /// sampler's state alone. `triggers` are the recording's meeting apps (canonical ids), the
    /// fallback when accessibility cannot point at the call window.
    fn capture_window_now(&self, triggers: Vec<String>) -> Reply<ScreenShare> {
        let _ = triggers;
        ready(Err("Snapshots are not available here".to_owned())).boxed()
    }
    /// Unlocked fork: who the meeting apps holding the microphone show speaking right now.
    fn active_speakers(&self) -> Reply<Vec<anlg_detect::MeetingActiveSpeakers>> {
        ready(Ok(Vec::new())).boxed()
    }
    /// Unlocked fork: who a Teams call holding the microphone shows speaking, read from its
    /// window (the outlined tiles' name labels) for when accessibility names nobody. `None`
    /// when no Teams call holds the microphone. The capture stays in memory and is dropped.
    fn teams_screen_speakers(&self) -> Reply<Option<anlg_detect::MeetingActiveSpeakers>> {
        ready(Ok(None)).boxed()
    }
    fn screen_recording_denied(&self) -> bool;
    fn open_url(&self, url: &str) -> Result<(), String>;
}

#[derive(Clone)]
pub struct InstalledMeetingApps(pub Arc<dyn MeetingApps>);

impl Global for InstalledMeetingApps {}

pub fn installed(cx: &App) -> Option<Arc<dyn MeetingApps>> {
    cx.try_global::<InstalledMeetingApps>()
        .map(|installed| installed.0.clone())
}

/// Browsers, where a stopped microphone may only be a closed tab (`BROWSER_AUTO_STOP_APP_IDS`).
pub const BROWSER_APP_IDS: &[&str] = &[
    "at.studio.AsideBrowser",
    "app.zen-browser.zen",
    "ai.perplexity.comet",
    "com.apple.Safari",
    "com.apple.SafariTechnologyPreview",
    "com.browseros.BrowserOS",
    "com.brave.Browser",
    "com.brave.Browser.beta",
    "com.brave.Browser.nightly",
    "com.brave.Browser.origin",
    "com.duckduckgo.macos.browser",
    "chrome",
    "comet",
    "chromium",
    "chromium-browser",
    "com.google.Chrome",
    "com.google.Chrome.canary",
    "firefox",
    "google-chrome",
    "google-chrome-beta",
    "google-chrome-stable",
    "microsoft-edge",
    "msedge",
    "helium",
    "com.kagi.kagimacOS",
    "com.kagi.kagimacOS.RC",
    "com.microsoft.edgemac",
    "com.microsoft.edgemac.Beta",
    "com.microsoft.edgemac.Canary",
    "com.microsoft.edgemac.Dev",
    "com.operasoftware.Opera",
    "com.operasoftware.OperaDeveloper",
    "com.operasoftware.OperaGX",
    "com.operasoftware.OperaNext",
    "opera",
    "com.nousresearch.hermes",
    "com.sigmaos.sigmaos.macos",
    "com.vivaldi.Vivaldi",
    "vivaldi",
    "company.thebrowser.Browser",
    "company.thebrowser.dia",
    "net.imput.helium",
    "net.mullvad.mullvadbrowser",
    "net.waterfox.waterfox",
    "org.chromium.Chromium",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.librewolf",
    "org.mozilla.nightly",
    "org.torproject.torbrowser",
    "zen",
];

/// Calling apps from shipping's `MIC_APP_NOTIFICATION_OVERRIDES`: (bundle ids, names).
const CALL_APPS: &[(&[&str], &[&str])] = &[
    (
        &[
            "/usr/libexec/avconferenced",
            "com.apple.avconferenced",
            "com.apple.TelephonyUtilities",
            "com.apple.TelephonyUtilities.callservicesd",
        ],
        &["av capture", "avcapture", "avconferenced", "iphone call"],
    ),
    (&["com.apple.FaceTime"], &["facetime"]),
    (
        &["us.zoom.xos", "zoom", "Zoom.exe"],
        &["zoom", "zoom helper", "zoom workplace"],
    ),
    (
        &[
            "com.microsoft.teams",
            "com.microsoft.teams2",
            "ms-teams",
            "teams",
            "teams-for-linux",
        ],
        &[
            "microsoft teams",
            "microsoft teams helper",
            "teams",
            "teams helper",
        ],
    ),
    (
        &[
            "Cisco-Systems.Spark",
            "com.cisco.webex",
            "com.cisco.webexmeetingsapp",
        ],
        &["cisco webex", "webex", "webex helper", "webex meetings"],
    ),
    (
        &[
            "com.slack.Slack",
            "com.tinyspeck.slackmacgap",
            "slack",
            "slack-desktop",
            "Slack.exe",
        ],
        &["slack", "slack helper"],
    ),
    (
        &["com.kakao.KakaoTalkMac"],
        &["kakaotalk", "kakaotalk helper"],
    ),
    (&["net.whatsapp.WhatsApp"], &["whatsapp", "whatsapp helper"]),
    (
        &["com.hnc.Discord", "com.discordapp.Discord"],
        &["discord", "discord helper"],
    ),
    (
        &["org.whispersystems.signal-desktop"],
        &["signal", "signal helper"],
    ),
    (
        &["ru.keepcoder.Telegram", "ru.keepcoder.TelegramLite"],
        &["telegram", "telegram helper", "telegram lite"],
    ),
    (&["jp.naver.line.mac"], &["line", "line helper"]),
    (&["com.facebook.archon"], &["messenger", "messenger helper"]),
];

pub fn is_browser(id: &str) -> bool {
    BROWSER_APP_IDS.contains(&id)
}

/// A known calling app that is not a browser, so its window reports its own call.
pub fn is_native_call_app(app: &MicApp) -> bool {
    !is_browser(&app.id)
        && CALL_APPS
            .iter()
            .any(|(ids, _)| ids.contains(&app.id.as_str()))
}

/// Shipping's `isMeetingCapableMicApp`: a browser or a known calling app.
pub fn is_meeting_capable(app: &MicApp) -> bool {
    let name = app.name.trim().to_lowercase();
    is_browser(&app.id)
        || CALL_APPS
            .iter()
            .any(|(ids, names)| names.contains(&name.as_str()) || ids.contains(&app.id.as_str()))
}

/// What `anlg_detect::capture_meeting_window` answers when no window belongs to the app.
const WINDOW_NOT_FOUND: &str = "meeting window not found";

/// One place "Take snapshot" looks for the meeting window, in the order tried.
#[derive(Debug, Clone, PartialEq)]
enum SnapshotTarget {
    /// The window accessibility inspected, by index into the inspections.
    Inspected(usize),
    /// Any window of a recording's app, helper processes included, found by name.
    App(MicApp),
}

/// The recording's meeting apps for a snapshot: its triggers, then meeting apps still on the
/// microphone, each with the name its windows carry.
fn snapshot_apps(triggers: &[String], mic: &[MicApp]) -> Vec<MicApp> {
    let mut apps: Vec<MicApp> = Vec::new();
    let named = |id: &str| {
        let name = mic
            .iter()
            .find(|app| app.id == id)
            .map(|app| app.name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| {
                crate::meeting::automation::apps::display_name(&MicApp::new(id, ""))
            });
        MicApp::new(id, name)
    };
    let mic_meeting_apps = mic
        .iter()
        .filter(|app| is_meeting_capable(app) && !crate::meeting::automation::apps::is_own(app))
        .map(|app| app.id.as_str());
    for id in triggers.iter().map(String::as_str).chain(mic_meeting_apps) {
        let id = id.trim();
        if !id.is_empty() && !apps.iter().any(|app| app.id == id) {
            apps.push(named(id));
        }
    }
    apps
}

/// A shared screen first, then a window in a call, then the recording's apps as inspected,
/// then any window of those apps, then every other meeting window. Teams hides its call from
/// accessibility while it is not the front app, and a browser on another Space reports no
/// window, so no single inspection can be trusted to point at the meeting.
fn snapshot_targets(inspections: &[Inspection], apps: &[MicApp]) -> Vec<SnapshotTarget> {
    let recorded = |inspection: &Inspection| apps.iter().any(|app| app.id == inspection.app.id);
    let mut order: Vec<usize> = (0..inspections.len()).collect();
    order.sort_by_key(|&index| {
        let inspection = &inspections[index];
        std::cmp::Reverse((
            inspection.remote_screen_share,
            inspection.active_call,
            recorded(inspection),
            inspection.window_title.is_some(),
        ))
    });
    let (first, rest): (Vec<usize>, Vec<usize>) = order.into_iter().partition(|&index| {
        let inspection = &inspections[index];
        inspection.remote_screen_share || inspection.active_call || recorded(inspection)
    });
    first
        .into_iter()
        .map(SnapshotTarget::Inspected)
        .chain(
            apps.iter()
                .filter(|app| !app.name.trim().is_empty())
                .cloned()
                .map(SnapshotTarget::App),
        )
        .chain(rest.into_iter().map(SnapshotTarget::Inspected))
        .collect()
}

fn window_not_found_message(inspections: &[Inspection], apps: &[MicApp]) -> String {
    let name = apps
        .iter()
        .map(|app| app.name.trim())
        .chain(
            inspections
                .iter()
                .map(|inspection| inspection.app.name.trim()),
        )
        .find(|name| !name.is_empty());
    match name {
        Some(name) => format!("couldn't find the {name} meeting window"),
        None => "couldn't find a meeting window".to_owned(),
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// `crates/detect` behind one dedicated thread: accessibility IPC is synchronous and can
/// stall for minutes on large browser trees, so walks never run concurrently or on the UI.
pub struct DetectMeetingApps {
    jobs: Mutex<mpsc::Sender<Job>>,
    sampler: Arc<Mutex<anlg_detect::ScreenShareSampler>>,
}

impl DetectMeetingApps {
    pub fn spawn() -> std::io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("meeting-ax".into())
            .spawn(move || {
                for job in queue {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                }
            })?;
        Ok(Self {
            jobs: Mutex::new(jobs),
            sampler: Arc::default(),
        })
    }

    fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Reply<T> {
        let (send, receive) = oneshot::channel();
        let queued = self
            .jobs
            .lock()
            .map_err(|_| "meeting accessibility worker stopped".to_owned())
            .and_then(|jobs| {
                jobs.send(Box::new(move || {
                    let _ = send.send(job());
                }))
                .map_err(|_| "meeting accessibility worker stopped".to_owned())
            });
        match queued {
            Ok(()) => receive
                .map(|result| {
                    result.unwrap_or_else(|_| Err("meeting accessibility worker stopped".into()))
                })
                .boxed(),
            Err(error) => ready(Err(error)).boxed(),
        }
    }
}

fn is_teams(id: &str) -> bool {
    id.contains("com.microsoft.teams")
}

fn mic_apps() -> Result<Vec<MicApp>, String> {
    anlg_detect::list_mic_using_apps()
        .map(|apps| {
            let mut converted: Vec<MicApp> = Vec::new();
            for app in apps.into_iter().map(|app| {
                crate::meeting::automation::apps::canonical(MicApp::new(app.id, app.name))
            }) {
                if !converted.iter().any(|known| known.id == app.id) {
                    converted.push(app);
                }
            }
            converted
        })
        .map_err(|error| error.to_string())
}

impl MeetingApps for DetectMeetingApps {
    fn mic_apps(&self) -> Reply<Vec<MicApp>> {
        ready(mic_apps()).boxed()
    }

    fn inspect(&self) -> Reply<Vec<Inspection>> {
        self.run(|| Ok(anlg_detect::inspect_meeting_accessibility()))
    }

    fn send_chat(&self, message: String, mic_app_ids: Vec<String>) -> Reply<ChatSend> {
        // Only apps still on the microphone may receive the message (`intersect_mic_active_bundle_ids`).
        self.run(move || {
            let current = mic_apps()?;
            let mut verified: Vec<String> = current
                .into_iter()
                .map(|app| app.id.trim().to_owned())
                .filter(|id| mic_app_ids.iter().any(|requested| requested.trim() == id))
                .collect();
            verified.sort();
            verified.dedup();
            Ok(anlg_detect::send_meeting_chat_message(message, verified))
        })
    }

    fn capture_chat(&self) -> Reply<ChatCapture> {
        self.run(|| {
            let ids = mic_apps()?.into_iter().map(|app| app.id).collect();
            Ok(anlg_detect::capture_meeting_chat_messages(ids))
        })
    }

    fn active_speakers(&self) -> Reply<Vec<anlg_detect::MeetingActiveSpeakers>> {
        self.run(|| {
            let ids: Vec<String> = mic_apps()?.into_iter().map(|app| app.id).collect();
            Ok(anlg_detect::inspect_meeting_active_speakers(&ids))
        })
    }

    fn teams_screen_speakers(&self) -> Reply<Option<anlg_detect::MeetingActiveSpeakers>> {
        self.run(|| {
            let Some(teams) = mic_apps()?.into_iter().find(|app| is_teams(&app.id)) else {
                return Ok(None);
            };
            // Find the call window the way `capture_screen` does: the process accessibility
            // inspected (it reports the pid even when not trusted), else Teams' windows by name.
            let inspection = anlg_detect::inspect_meeting_accessibility()
                .into_iter()
                .filter(|inspection| is_teams(&inspection.app.id))
                .max_by_key(|inspection| {
                    (inspection.active_call, inspection.window_title.is_some())
                });
            let names = match &inspection {
                Some(inspection) => anlg_detect::speaking_names_from_window(
                    inspection.pid,
                    inspection.window_title.as_deref(),
                )
                .or_else(|_| anlg_detect::speaking_names_from_app(&teams.name)),
                None => anlg_detect::speaking_names_from_app(&teams.name),
            }?;
            Ok(Some(anlg_detect::MeetingActiveSpeakers {
                app_id: teams.id,
                platform: MeetingPlatform::MicrosoftTeams,
                names,
                self_names: Vec::new(),
            }))
        })
    }

    fn capture_screen(&self, reset: bool, include_own: bool) -> Reply<ScreenShare> {
        let sampler = self.sampler.clone();
        self.run(move || {
            let mut sampler = sampler.lock().map_err(|error| error.to_string())?;
            if reset {
                *sampler = anlg_detect::ScreenShareSampler::default();
            }
            let mut inspections = anlg_detect::inspect_meeting_accessibility();
            if include_own
                && !inspections
                    .iter()
                    .any(|inspection| inspection.remote_screen_share)
            {
                // Unlocked fork: a sharing toolbar accessibility could not read still counts.
                anlg_detect::mark_own_share_toolbar_on_screen(&mut inspections);
            }
            let Some(target) = sampler.follow_share(&inspections, include_own) else {
                sampler.pause();
                return Ok(ScreenShare::default());
            };
            let own_screen = target.is_own();
            let inspection = target.inspection();
            let captured = if own_screen {
                anlg_detect::capture_presented_screen(inspection)
            } else {
                anlg_detect::capture_meeting_window(
                    inspection.pid,
                    inspection.window_title.as_deref(),
                )
            };
            let image = captured.inspect_err(|_| {
                sampler.unfollow();
                sampler.pause();
            })?;
            let platform = Some(inspection.platform.clone());
            if !sampler.observe(anlg_detect::FrameSignature::of(&image)) {
                return Ok(ScreenShare {
                    platform,
                    own_screen,
                    ..Default::default()
                });
            }
            let (jpeg, width, height) = anlg_detect::encode_capture_jpeg(&image)?;
            Ok(ScreenShare {
                platform,
                jpeg: Some(jpeg),
                width,
                height,
                own_screen,
            })
        })
    }

    fn capture_window_now(&self, triggers: Vec<String>) -> Reply<ScreenShare> {
        self.run(move || {
            let inspections = anlg_detect::inspect_meeting_accessibility();
            let mic = mic_apps().unwrap_or_default();
            let apps = snapshot_apps(&triggers, &mic);
            let mut not_found = true;
            let mut last_error = None;
            for target in snapshot_targets(&inspections, &apps) {
                let (captured, platform) = match &target {
                    SnapshotTarget::Inspected(index) => {
                        let inspection = &inspections[*index];
                        (
                            anlg_detect::capture_meeting_window(
                                inspection.pid,
                                inspection.window_title.as_deref(),
                            ),
                            Some(inspection.platform.clone()),
                        )
                    }
                    SnapshotTarget::App(app) => (
                        anlg_detect::capture_app_meeting_window(&app.name),
                        inspections
                            .iter()
                            .find(|inspection| inspection.app.id == app.id)
                            .map(|inspection| inspection.platform.clone()),
                    ),
                };
                match captured {
                    Ok(image) => {
                        let (jpeg, width, height) = anlg_detect::encode_capture_jpeg(&image)?;
                        return Ok(ScreenShare {
                            platform,
                            jpeg: Some(jpeg),
                            width,
                            height,
                            own_screen: false,
                        });
                    }
                    Err(error) => {
                        tracing::debug!(?target, %error, "snapshot candidate not captured");
                        not_found &= error == WINDOW_NOT_FOUND;
                        last_error = Some(error);
                    }
                }
            }
            match last_error {
                Some(error) if !not_found => Err(error),
                _ => Err(window_not_found_message(&inspections, &apps)),
            }
        })
    }

    fn screen_recording_denied(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            #[link(name = "CoreGraphics", kind = "framework")]
            unsafe extern "C" {
                fn CGPreflightScreenCaptureAccess() -> bool;
            }
            // SAFETY: a side-effect-free TCC preflight with no arguments.
            !unsafe { CGPreflightScreenCaptureAccess() }
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        crate::platform::os::open(url).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspection(id: &str, name: &str, pid: i32, call: bool, title: Option<&str>) -> Inspection {
        Inspection {
            active_call: call,
            app: MeetingApp {
                id: id.into(),
                name: name.into(),
            },
            pid,
            platform: MeetingPlatform::Unknown,
            surface: MeetingSurface::Native,
            accessibility_trusted: true,
            window_title: title.map(Into::into),
            remote_screen_share: false,
            local_screen_share: false,
            local_share_bounds: None,
            warnings: Vec::new(),
        }
    }

    const TEAMS: &str = "com.microsoft.teams2";
    const CHROME: &str = "com.google.Chrome";

    #[test]
    fn teams_in_the_background_is_tried_before_idle_browsers() {
        // What the probe saw mid-call: Teams not in front reports no call and no title, and a
        // second Chrome process with no windows came last, so the old max_by_key picked it.
        let inspections = [
            inspection(TEAMS, "Microsoft Teams", 2441, false, None),
            inspection(CHROME, "Google Chrome", 4277, false, None),
            inspection(CHROME, "Google Chrome", 44066, false, None),
        ];
        let apps = snapshot_apps(
            &[TEAMS.to_owned()],
            &[MicApp::new(TEAMS, "Microsoft Teams")],
        );
        assert_eq!(
            snapshot_targets(&inspections, &apps),
            vec![
                SnapshotTarget::Inspected(0),
                SnapshotTarget::App(MicApp::new(TEAMS, "Microsoft Teams")),
                SnapshotTarget::Inspected(1),
                SnapshotTarget::Inspected(2),
            ]
        );
    }

    #[test]
    fn a_call_or_shared_screen_comes_first() {
        let mut sharing = inspection(CHROME, "Google Chrome", 7, false, Some("Meet"));
        sharing.remote_screen_share = true;
        let inspections = [
            inspection(TEAMS, "Microsoft Teams", 1, false, None),
            inspection("us.zoom.xos", "zoom.us", 2, true, Some("Zoom Meeting")),
            sharing,
        ];
        let apps = snapshot_apps(&[TEAMS.to_owned()], &[]);
        assert_eq!(
            snapshot_targets(&inspections, &apps),
            vec![
                SnapshotTarget::Inspected(2),
                SnapshotTarget::Inspected(1),
                SnapshotTarget::Inspected(0),
                SnapshotTarget::App(MicApp::new(TEAMS, "Microsoft Teams")),
            ]
        );
    }

    #[test]
    fn without_inspections_the_recording_apps_are_captured_by_name() {
        let mic = [
            MicApp::new(CHROME, "Google Chrome"),
            MicApp::new("com.example.Notes", "Notes"),
        ];
        let apps = snapshot_apps(&[TEAMS.to_owned()], &mic);
        assert_eq!(
            apps,
            vec![
                MicApp::new(TEAMS, "Microsoft Teams"),
                MicApp::new(CHROME, "Google Chrome"),
            ]
        );
        assert_eq!(
            snapshot_targets(&[], &apps),
            vec![
                SnapshotTarget::App(MicApp::new(TEAMS, "Microsoft Teams")),
                SnapshotTarget::App(MicApp::new(CHROME, "Google Chrome")),
            ]
        );
    }

    #[test]
    fn the_error_names_the_meeting_app() {
        let apps = snapshot_apps(&[TEAMS.to_owned()], &[]);
        assert_eq!(
            window_not_found_message(&[], &apps),
            "couldn't find the Microsoft Teams meeting window"
        );
        assert_eq!(
            window_not_found_message(&[], &[]),
            "couldn't find a meeting window"
        );
    }
}
