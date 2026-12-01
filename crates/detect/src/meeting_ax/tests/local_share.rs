//! Unlocked fork: recognising that we are the one presenting.

use super::*;

#[test]
fn own_share_banners_and_stage_labels() {
    for label in [
        "You are presenting",
        "You're presenting to everyone",
        "You\u{2019}re sharing your screen",
        "You are screen sharing",
        "Your screen is being shared",
        "Content shared by you",
        "Você está apresentando",
        "Está apresentando",
        "Você está compartilhando sua tela",
        "Conteúdo compartilhado por você",
        "Stai presentando",
        "Stai condividendo lo schermo",
        "Estás presentando",
        "Usted está presentando",
        "meet.google.com is sharing your screen.",
        "teams.microsoft.com is sharing a window.",
        "app.zoom.us is sharing this tab",
        "meet.google.com está compartilhando sua tela.",
    ] {
        assert!(label_indicates_local_screen_share(label), "{label}");
    }
    for label in [
        // Someone else's share
        "Alex Kim is presenting",
        "You are viewing Alex Kim's screen",
        "Content shared by Jordan Lee",
        "Ana Souza está apresentando",
        "Tela de Ana Souza",
        // Controls that only offer to share
        "Share screen",
        "Present now",
        "Share",
        // A site that is not a meeting
        "docs.google.com is sharing your screen.",
        "",
    ] {
        assert!(!label_indicates_local_screen_share(label), "{label}");
    }
}

#[test]
fn own_share_controls_are_buttons_only_the_presenter_sees() {
    for label in [
        "Stop sharing",
        "Stop presenting",
        "Stop Share",
        "Stop sharing (⌘+Shift+E)",
        "Stop Share, button",
        "Give control",
        "Parar de compartilhar",
        "Parar de apresentar",
        "Interromper apresentação",
        "Dar controle",
        "Interrompi presentazione",
        "Smetti di condividere",
        "Dejar de compartir",
        "Detener presentación",
    ] {
        let node = fixture_node(1, "AXButton", label, &[0]);
        assert!(is_local_share_control(&node), "{label}");
        // The same words in plain text are not a control.
        let text = fixture_node(2, "AXStaticText", label, &[1]);
        assert!(!is_local_share_control(&text), "{label} as text");
    }
    for label in [
        "Share",
        "Share screen",
        "Present now",
        "Take control",
        "Stop video",
        "Request control",
        "Stop sharing video",
    ] {
        let node = fixture_node(1, "AXButton", label, &[0]);
        assert!(!is_local_share_control(&node), "{label}");
    }
    let mut disabled = fixture_node(1, "AXButton", "Stop sharing", &[0]);
    disabled.enabled = Some(false);
    assert!(!is_local_share_control(&disabled));
}

#[test]
fn browser_indicator_names_the_meeting() {
    assert_eq!(
        browser_share_indicator_platform("meet.google.com is sharing your screen."),
        Some(MeetingPlatform::GoogleMeet)
    );
    assert_eq!(
        browser_share_indicator_platform("teams.live.com is sharing a window"),
        Some(MeetingPlatform::MicrosoftTeams)
    );
    assert_eq!(
        browser_share_indicator_platform("us05web.zoom.us is sharing your screen"),
        Some(MeetingPlatform::Zoom)
    );
    // Platforms outside the feature and other sites are ignored.
    assert_eq!(
        browser_share_indicator_platform("app.slack.com is sharing your screen"),
        None
    );
    assert_eq!(
        browser_share_indicator_platform("Ana Souza is sharing your screen"),
        None
    );
    assert_eq!(browser_share_indicator_platform("Ana is presenting"), None);
    // The indicator is never someone else's share.
    assert!(!label_indicates_remote_screen_share(
        "meet.google.com is sharing your screen."
    ));
}

/// New Teams' meeting window while we present: the stage says "Content shared by you" and the
/// control bar offers "Stop sharing".
fn teams_presenting(stage: &str, stop: Option<&str>) -> Vec<AxNode> {
    let mut nodes = vec![
        fixture_node(0, "AXToolbar", "Meeting controls", &[0]),
        fixture_node(1, "AXButton", "Leave", &[0, 0]),
        fixture_node(2, "AXGroup", "Shared content view", &[1]),
        fixture_node(3, "AXMenuItem", stage, &[1, 0]),
    ];
    if let Some(stop) = stop {
        nodes.push(fixture_node(4, "AXButton", stop, &[0, 1]));
    }
    nodes
}

#[test]
fn teams_meeting_window_shows_our_own_share() {
    let nodes = teams_presenting("Content shared by you", Some("Stop sharing"));
    let mut share = LocalShare::default();
    share.observe(&MeetingPlatform::MicrosoftTeams, &nodes, true);
    assert!(share.found());
    assert_eq!(share.platform, Some(MeetingPlatform::MicrosoftTeams));
    // The call window's own controls say nothing about the presented display.
    assert_eq!(share.toolbar_bounds, None);
    assert!(!nodes_show_remote_screen_share(&nodes));

    // Either signal alone is enough.
    for nodes in [
        teams_presenting("Content shared by you", None),
        teams_presenting("Jordan Lee, muted", Some("Stop sharing")),
    ] {
        let mut share = LocalShare::default();
        share.observe(&MeetingPlatform::MicrosoftTeams, &nodes, true);
        assert!(share.found());
    }

    // Someone else presenting is not our share.
    let mut share = LocalShare::default();
    share.observe(
        &MeetingPlatform::MicrosoftTeams,
        &teams_presenting("Content shared by Jordan Lee", None),
        true,
    );
    assert!(!share.found());
}

#[test]
fn a_sharing_toolbar_window_points_at_the_presented_display() {
    // Zoom hides its meeting window while we share and shows a toolbar on the shared display.
    let toolbar = vec![
        node(0, "AXStaticText", "You are screen sharing", None),
        {
            let mut stop = fixture_node(1, "AXButton", "Stop Share", &[1]);
            stop.bounds = Some(AxRect {
                x: 2400.0,
                y: 10.0,
                width: 90.0,
                height: 28.0,
            });
            stop
        },
    ];
    let mut share = LocalShare::default();
    share.observe(&MeetingPlatform::Zoom, &toolbar, false);
    assert!(share.found());
    // The banner has no frame; the Stop Share button's is used.
    assert_eq!(share.toolbar_bounds.map(|bounds| bounds.x), Some(2400.0));

    // The banner alone still says we are presenting.
    let mut share = LocalShare::default();
    share.observe(&MeetingPlatform::Zoom, &toolbar[..1], false);
    assert!(share.found());
    assert_eq!(share.toolbar_bounds, None);

    // Platforms outside the feature are ignored.
    let mut share = LocalShare::default();
    share.observe(&MeetingPlatform::Slack, &toolbar, false);
    assert!(!share.found());
}

#[test]
fn the_browser_indicator_window_counts_with_its_frame() {
    let indicator = vec![
        node(
            0,
            "AXStaticText",
            "meet.google.com is sharing your screen.",
            None,
        ),
        fixture_node(1, "AXButton", "Stop sharing", &[1]),
        fixture_node(2, "AXButton", "Hide", &[2]),
    ];
    let mut share = LocalShare::default();
    share.observe_browser_indicator(&indicator);
    assert_eq!(share.platform, Some(MeetingPlatform::GoogleMeet));
    assert!(share.toolbar_bounds.is_some());

    // A browser window that is not a capture indicator.
    let mut share = LocalShare::default();
    share.observe_browser_indicator(&[fixture_node(0, "AXButton", "Stop sharing", &[0])]);
    assert!(!share.found());
}
