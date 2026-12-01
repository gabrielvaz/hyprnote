#![cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
//! Unlocked fork: whether a meeting shows that this Mac is presenting its own screen.
//!
//! The meeting apps say so in their own UI: a "Stop sharing"/"Stop presenting"/"Stop Share"
//! control, a "You're presenting" banner, Teams' "Content shared by you" stage or its
//! presenter-only "Give control", and the browser's "meet.google.com is sharing your screen"
//! indicator. Labels are compared folded (see `fold_label`).

use super::node::{fold_label, node_labels};
use super::{AxNode, AxRect, MeetingPlatform, platform::browser_platform_from_url};

/// Controls a meeting only offers to the person who is sharing: Teams' "Stop sharing" and
/// "Give control", Google Meet's "Stop presenting", Zoom's "Stop Share".
const LOCAL_SHARE_CONTROLS: &[&str] = &[
    "stop sharing",
    "stop presenting",
    "stop share",
    "stop screen share",
    "stop screen sharing",
    "stop sharing screen",
    "stop sharing your screen",
    "give control",
    // pt-BR
    "parar de compartilhar",
    "parar compartilhamento",
    "parar o compartilhamento",
    "parar de apresentar",
    "parar apresentacao",
    "interromper compartilhamento",
    "interromper o compartilhamento",
    "interromper apresentacao",
    "dar controle",
    "conceder controle",
    // it
    "interrompi condivisione",
    "interrompi la condivisione",
    "interrompi presentazione",
    "smetti di condividere",
    "smetti di presentare",
    "cedi il controllo",
    "concedi il controllo",
    // es
    "dejar de compartir",
    "detener uso compartido",
    "dejar de presentar",
    "detener presentacion",
    "ceder el control",
    "dar control",
];

/// Starts of banners that tell the presenter they are sharing.
const LOCAL_SHARE_BANNERS: &[&str] = &[
    "you are presenting",
    "you're presenting",
    "you are sharing",
    "you're sharing",
    "you are screen sharing",
    "you're screen sharing",
    "your screen is being shared",
    // pt-BR ("Está apresentando" is new Teams' own-share banner in the formal voice)
    "voce esta apresentando",
    "voce esta compartilhando",
    "esta apresentando",
    "sua tela esta sendo compartilhada",
    // it
    "stai presentando",
    "stai condividendo",
    // es
    "estas presentando",
    "esta presentando",
    "usted esta presentando",
    "estas compartiendo",
];

/// New Teams' stage while we present: "Content shared by you".
const CONTENT_SHARED_BY_YOU: &[&str] = &[
    "content shared by you",
    "content shared by me",
    "conteudo compartilhado por voce",
    "contenuto condiviso da te",
    "contenido compartido por ti",
    "contenido compartido por usted",
];

/// The browser's capture indicator: "meet.google.com is sharing your screen.", "… is sharing a
/// window", "… is sharing this tab"; Chrome's Portuguese, Italian and Spanish wording.
const BROWSER_INDICATOR_INFIXES: &[&str] = &[
    " is sharing your screen",
    " is sharing a window",
    " is sharing your window",
    " is sharing this tab",
    " is sharing a tab",
    " esta compartilhando sua tela",
    " esta compartilhando uma janela",
    " esta compartilhando esta guia",
    " sta condividendo il tuo schermo",
    " sta condividendo una finestra",
    " esta compartiendo tu pantalla",
    " esta compartiendo una ventana",
];

/// Platforms whose own-share labels are recognised.
pub(super) fn supports_local_share(platform: &MeetingPlatform) -> bool {
    matches!(
        platform,
        MeetingPlatform::MicrosoftTeams | MeetingPlatform::Zoom | MeetingPlatform::GoogleMeet
    )
}

/// Drops tooltip suffixes such as "Stop sharing (⌘+Shift+E)" or "Stop Share, button".
fn control_name(label: &str) -> &str {
    label
        .split(['(', ','])
        .next()
        .unwrap_or_default()
        .trim()
        .trim_end_matches(['.', '…'])
        .trim()
}

/// A banner or stage label saying that we are the presenter.
pub(super) fn label_indicates_local_screen_share(label: &str) -> bool {
    let label = fold_label(label);
    if label.is_empty() || label.len() > 160 {
        return false;
    }
    let trimmed = control_name(&label);
    CONTENT_SHARED_BY_YOU.contains(&trimmed)
        || LOCAL_SHARE_BANNERS
            .iter()
            .any(|banner| label.starts_with(banner))
        || browser_share_indicator_platform(&label).is_some()
}

/// A control only the presenter sees ("Stop sharing", "Give control").
pub(super) fn is_local_share_control(node: &AxNode) -> bool {
    matches!(
        node.role.as_deref(),
        Some("AXButton") | Some("AXMenuItem") | Some("AXPopUpButton") | Some("AXLink")
    ) && node.enabled != Some(false)
        && node_labels(node)
            .any(|label| LOCAL_SHARE_CONTROLS.contains(&control_name(&fold_label(label))))
}

/// The meeting a browser's "<host> is sharing your screen" indicator names.
pub(super) fn browser_share_indicator_platform(label: &str) -> Option<MeetingPlatform> {
    let label = fold_label(label);
    let at = BROWSER_INDICATOR_INFIXES
        .iter()
        .find_map(|infix| label.find(infix))?;
    let host = label[..at]
        .trim()
        .trim_start_matches("https://")
        .trim_end_matches('/');
    if host.is_empty() || host.contains(char::is_whitespace) {
        return None;
    }
    browser_platform_from_url(Some(&format!("https://{host}/"))).filter(supports_local_share)
}

/// The nodes that show we are presenting.
fn local_share_evidence(nodes: &[AxNode]) -> impl Iterator<Item = &AxNode> {
    nodes.iter().filter(|node| {
        is_local_share_control(node) || node_labels(node).any(label_indicates_local_screen_share)
    })
}

/// What one inspection learned about our own share.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct LocalShare {
    pub(super) platform: Option<MeetingPlatform>,
    /// Where a sharing toolbar or indicator outside the meeting window sits. Meeting apps put
    /// those on the display being presented, so capture uses it to pick that display.
    pub(super) toolbar_bounds: Option<AxRect>,
}

impl LocalShare {
    /// Folds in one window's nodes. `meeting_window` is the call window itself, whose controls
    /// say nothing about which display is presented.
    pub(super) fn observe(
        &mut self,
        platform: &MeetingPlatform,
        nodes: &[AxNode],
        meeting_window: bool,
    ) {
        if !supports_local_share(platform) {
            return;
        }
        let mut evidence = local_share_evidence(nodes).peekable();
        if evidence.peek().is_none() {
            return;
        }
        self.platform.get_or_insert_with(|| platform.clone());
        if !meeting_window && self.toolbar_bounds.is_none() {
            // Banners carry no frame; the toolbar's buttons do.
            self.toolbar_bounds = evidence
                .find_map(|node| node.bounds.clone())
                .filter(|bounds| bounds.width > 0.0);
        }
    }

    /// Folds in a browser window without a page: the browser's own capture indicator.
    pub(super) fn observe_browser_indicator(&mut self, nodes: &[AxNode]) {
        let Some((platform, node)) = nodes.iter().find_map(|node| {
            node_labels(node)
                .find_map(browser_share_indicator_platform)
                .map(|platform| (platform, node))
        }) else {
            return;
        };
        self.platform.get_or_insert(platform);
        if self.toolbar_bounds.is_none() {
            // The indicator's text has no frame; its window's controls do.
            self.toolbar_bounds = node
                .bounds
                .clone()
                .or_else(|| nodes.iter().find_map(|node| node.bounds.clone()))
                .filter(|bounds| bounds.width > 0.0);
        }
    }

    pub(super) fn found(&self) -> bool {
        self.platform.is_some()
    }
}
