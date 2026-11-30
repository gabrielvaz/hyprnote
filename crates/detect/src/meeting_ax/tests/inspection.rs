use super::*;

#[test]
fn test_bounds_are_only_requested_for_visibility_sensitive_nodes() {
    assert!(!node_needs_bounds(
        &Some("AXStaticText".to_string()),
        false,
        Some("meeting transcript"),
    ));
    assert!(node_needs_bounds(
        &Some("AXButton".to_string()),
        false,
        Some("leave call"),
    ));
    assert!(node_needs_bounds(&Some("AXGroup".to_string()), true, None,));
    assert!(node_needs_bounds(
        &Some("AXStaticText".to_string()),
        false,
        Some("Write a message to everyone, press Shift + Enter for new line"),
    ));
}

#[test]
fn test_chat_inspection_does_not_use_writable_value_as_label() {
    let mut input = node(6, "AXTextArea", "", None);
    input.title = None;
    input.settable_value = true;
    input.value = Some("private draft".to_string());
    input.text = searchable_node_text(
        &input.role,
        &input.title,
        &input.value,
        &input.description,
        &input.placeholder,
        input.settable_value,
    );

    assert!(!input.text.contains("private draft"));
    assert!(candidate_chat_target(&input).is_none());
    assert_eq!(inspection_label(&input), None);

    let mut read_only_input = input.clone();
    read_only_input.settable_value = false;
    read_only_input.value = Some("private read-only text".to_string());
    read_only_input.text = searchable_node_text(
        &read_only_input.role,
        &read_only_input.title,
        &read_only_input.value,
        &read_only_input.description,
        &read_only_input.placeholder,
        read_only_input.settable_value,
    );
    assert!(!read_only_input.text.contains("private read-only text"));
    assert_eq!(node_labels(&read_only_input).count(), 0);

    let mut secure_input = read_only_input.clone();
    secure_input.role = Some("AXSecureTextField".to_string());
    secure_input.value = Some("private password".to_string());
    secure_input.text = searchable_node_text(
        &secure_input.role,
        &secure_input.title,
        &secure_input.value,
        &secure_input.description,
        &secure_input.placeholder,
        secure_input.settable_value,
    );
    assert!(!secure_input.text.contains("private password"));
    assert_eq!(node_labels(&secure_input).count(), 0);
}

#[test]
fn test_native_meeting_window_validation_is_evidence_backed() {
    let settings = [
        node(0, "AXWindow", "Zoom Workplace Settings", None),
        node(1, "AXStaticText", "Video", None),
        node(2, "AXButton", "Camera preview", None),
    ];
    let zoom_participant_tile = [node(
        3,
        "AXGroup",
        "Video render Ada Lovelace, Computer audio unmuted",
        None,
    )];
    let discord_voice = [node(4, "AXStaticText", "Voice connected", None)];

    assert!(!native_meeting_window_is_validated(
        &MeetingPlatform::Zoom,
        &settings,
    ));
    assert!(!native_meeting_window_is_validated(
        &MeetingPlatform::Zoom,
        &zoom_participant_tile,
    ));
    let current_linux_zoom = [
        node(4, "AXWindow", "Meeting", None),
        node(
            5,
            "AXButton",
            "Leave",
            Some(AxRect {
                x: 1224.0,
                y: 792.0,
                width: 78.0,
                height: 56.0,
            }),
        ),
    ];
    assert!(native_meeting_window_is_validated(
        &MeetingPlatform::Zoom,
        &current_linux_zoom,
    ));
    assert!(!native_meeting_window_is_validated(
        &MeetingPlatform::Zoom,
        &[node(6, "AXWindow", "Meeting", None)],
    ));
    assert!(!native_meeting_window_is_validated(
        &MeetingPlatform::Zoom,
        &[
            node(7, "AXWindow", "Leave meeting", None),
            node(
                8,
                "AXButton",
                "Leave",
                Some(AxRect {
                    x: 898.0,
                    y: 588.0,
                    width: 70.0,
                    height: 32.0,
                }),
            ),
        ],
    ));
    assert!(!native_meeting_window_is_validated(
        &MeetingPlatform::Zoom,
        &[node(
            9,
            "AXTabGroup",
            "John Jeong, Computer audio muted",
            None,
        )],
    ));
    assert!(native_meeting_window_is_validated(
        &MeetingPlatform::Discord,
        &discord_voice,
    ));
    for platform in [MeetingPlatform::MicrosoftTeams, MeetingPlatform::Webex] {
        assert!(!native_meeting_window_is_validated(
            &platform,
            &zoom_participant_tile,
        ));
    }
    assert!(native_meeting_window_is_validated(
        &MeetingPlatform::MicrosoftTeams,
        &[fixture_node(5, "AXButton", "Hang up", &[0])],
    ));
    assert!(!native_meeting_window_is_validated(
        &MeetingPlatform::MicrosoftTeams,
        &[fixture_node(6, "AXButton", "Leave", &[0])],
    ));
    assert!(native_meeting_window_is_validated(
        &MeetingPlatform::MicrosoftTeams,
        &[
            fixture_node(6, "AXButton", "Leave", &[0]),
            fixture_node(7, "AXToolbar", "Meeting controls", &[0]),
        ],
    ));
    assert!(native_meeting_window_is_validated(
        &MeetingPlatform::Webex,
        &[fixture_node(8, "AXButton", "Leave meeting", &[0])],
    ));
}

#[test]
fn test_native_fallback_evidence_marks_calls_active() {
    let discord_voice = [node(0, "AXStaticText", "Voice connected", None)];
    let teams_fallback = [
        fixture_node(1, "AXButton", "Leave", &[0]),
        fixture_node(2, "AXToolbar", "Meeting controls", &[0]),
    ];

    assert!(scoped_meeting_is_active(
        &MeetingPlatform::Discord,
        &discord_voice,
        true,
    ));
    assert!(scoped_meeting_is_active(
        &MeetingPlatform::MicrosoftTeams,
        &teams_fallback,
        true,
    ));
    assert!(!scoped_meeting_is_active(
        &MeetingPlatform::Discord,
        &discord_voice,
        false,
    ));
}

#[test]
fn test_remote_screen_share_ignores_own_share_and_share_controls() {
    for label in [
        "Alex Kim is presenting",
        "You are viewing Alex Kim's screen",
        "Priya is sharing their screen",
        "Alex Kim (Presentation)",
        "Alex Kim's screen, selected",
    ] {
        assert!(label_indicates_remote_screen_share(label), "{label}");
    }
    for label in [
        "You are presenting",
        "You're sharing your screen",
        "Stop presenting",
        "Share screen",
        "Present now",
        "Change screen",
        "Your screen",
    ] {
        assert!(!label_indicates_remote_screen_share(label), "{label}");
    }
}

#[test]
fn test_remote_screen_share_reads_portuguese_italian_and_spanish_labels() {
    for label in [
        // Teams and Google Meet
        "Ana Souza está apresentando",
        "Ana Souza esta apresentando",
        "Ana Souza está compartilhando a tela",
        "Marco Rossi sta presentando",
        "Marco Rossi sta condividendo lo schermo",
        "Ana López está presentando",
        "Ana López está compartiendo su pantalla",
        "Ana Souza (Apresentação)",
        "Marco Rossi (presentazione)",
        "Ana López (presentación)",
        "Tela de Ana Souza",
        "Tela de Ana Souza, selecionado",
        "Schermo di Marco Rossi",
        "Pantalla de Ana López",
        // Zoom
        "Você está visualizando a tela de Ana Souza",
        "Stai visualizzando lo schermo di Marco Rossi",
        "Está viendo la pantalla de Ana López",
        "Compartilhamento de tela de Ana Souza",
        "Condivisione schermo di Marco Rossi",
        // New Teams stage
        "Content shared by Jordan Lee",
        "Conteúdo compartilhado por Ana Souza",
        "Contenuto condiviso da Marco Rossi",
        "Contenido compartido por Ana López",
    ] {
        assert!(label_indicates_remote_screen_share(label), "{label}");
    }
    for label in [
        // Our own share and its banners
        "Você está apresentando",
        "Você está compartilhando sua tela",
        "Está apresentando",
        "Stai presentando",
        "Stai condividendo lo schermo",
        "Estás presentando",
        "Está presentando",
        "Usted está presentando",
        "Content shared by you",
        "Conteúdo compartilhado por você",
        // Share controls
        "Parar de apresentar",
        "Parar compartilhamento",
        "Interromper apresentação",
        "Compartilhar tela",
        "Compartilhamento de tela",
        "Apresentar agora",
        "Interrompi presentazione",
        "Condividi schermo",
        "Presenta ora",
        "Detener presentación",
        "Dejar de compartir",
        "Compartir pantalla",
        "Presentar ahora",
        // Our own screen and bare words
        "Sua tela",
        "Il tuo schermo",
        "Tu pantalla",
        "Tela de ",
        "Shared content view",
    ] {
        assert!(!label_indicates_remote_screen_share(label), "{label}");
    }
}

/// The share stage of a live new-Teams (English UI) meeting as Accessibility reported it, trimmed
/// to the nodes that matter.
fn teams_share_stage(take_control: bool, stage_label: &str) -> Vec<AxNode> {
    let mut nodes = vec![
        fixture_node(0, "AXToolbar", "Meeting controls", &[0]),
        fixture_node(1, "AXButton", "Unmute mic", &[0, 0]),
        fixture_node(2, "AXButton", "Share", &[0, 1]),
        fixture_node(3, "AXButton", "Annotate", &[0, 2]),
        fixture_node(4, "AXGroup", "Calling controls", &[1]),
        fixture_node(5, "AXButton", "Leave", &[1, 0]),
        fixture_node(6, "AXGroup", "Shared content view", &[2]),
        fixture_node(7, "AXMenuItem", stage_label, &[2, 0]),
        fixture_node(8, "AXStaticText", "Jordan Lee", &[2, 0, 0]),
    ];
    if take_control {
        nodes.push(fixture_node(9, "AXButton", "Take control", &[0, 3]));
    }
    nodes
}

#[test]
fn test_new_teams_english_share_stage_is_a_remote_share() {
    let stage = teams_share_stage(true, "Content shared by Jordan Lee");
    assert!(scoped_meeting_is_active(
        &MeetingPlatform::MicrosoftTeams,
        &stage,
        true,
    ));
    assert!(nodes_show_remote_screen_share(&stage));
    // Either signal is enough on its own.
    assert!(nodes_show_remote_screen_share(&teams_share_stage(
        false,
        "Content shared by Jordan Lee",
    )));
    assert!(nodes_show_remote_screen_share(&teams_share_stage(
        true,
        "Jordan Lee, muted",
    )));
    // Our own share: Annotate and the stage group stay, but no "Take control" and no other sharer.
    assert!(!nodes_show_remote_screen_share(&teams_share_stage(
        false,
        "Content shared by you",
    )));
    let mut disabled = teams_share_stage(true, "Jordan Lee, muted");
    disabled.last_mut().unwrap().enabled = Some(false);
    assert!(!nodes_show_remote_screen_share(&disabled));
    for label in ["Give control", "Stop sharing", "Annotate"] {
        let mut nodes = teams_share_stage(false, "Jordan Lee, muted");
        nodes.push(fixture_node(10, "AXButton", label, &[0, 4]));
        assert!(!nodes_show_remote_screen_share(&nodes), "{label}");
    }
}

#[test]
fn test_localized_teams_and_zoom_calls_are_active() {
    for (leave, surface) in [
        ("Sair", "Controles de reunião"),
        ("Sair", "Chat da reunião"),
        ("Abbandona", "Controlli riunione"),
        ("Esci", "Controlli della chiamata"),
        ("Salir", "Controles de la reunión"),
    ] {
        let nodes = [
            fixture_node(1, "AXButton", leave, &[0]),
            fixture_node(2, "AXToolbar", surface, &[0]),
        ];
        assert!(
            native_meeting_window_is_validated(&MeetingPlatform::MicrosoftTeams, &nodes),
            "{leave} + {surface}"
        );
        // Leave alone is not a call.
        assert!(!native_meeting_window_is_validated(
            &MeetingPlatform::MicrosoftTeams,
            &nodes[..1],
        ));
    }
    for hang_up in ["Desligar", "Riaggancia", "Colgar"] {
        assert!(native_meeting_window_is_validated(
            &MeetingPlatform::MicrosoftTeams,
            &[fixture_node(1, "AXButton", hang_up, &[0])],
        ));
    }
    for (window, leave) in [
        ("Reunião Zoom", "Sair"),
        ("Riunione Zoom", "Esci"),
        ("Reunión de Zoom", "Salir"),
    ] {
        let mut scope = node(0, "AXWindow", window, None);
        scope.title = Some(window.to_string());
        assert!(native_meeting_window_is_validated(
            &MeetingPlatform::Zoom,
            &[scope, fixture_node(1, "AXButton", leave, &[0])],
        ));
    }
    assert!(native_meeting_window_is_validated(
        &MeetingPlatform::Discord,
        &[node(0, "AXStaticText", "Voz conectada", None)],
    ));
    for (platform, label) in [
        (MeetingPlatform::GoogleMeet, "Sair da chamada"),
        (MeetingPlatform::GoogleMeet, "Abbandona la chiamata"),
        (MeetingPlatform::GoogleMeet, "Salir de la llamada"),
        (MeetingPlatform::Webex, "Sair da reunião"),
        (MeetingPlatform::Webex, "Abbandona riunione"),
    ] {
        assert!(
            is_platform_active_call_control(&platform, &fixture_node(1, "AXButton", label, &[0])),
            "{label}"
        );
    }
    // A bare "Sair" does not classify a browser page as Zoom.
    assert!(!is_platform_meeting_control(
        &MeetingPlatform::Zoom,
        &fixture_node(1, "AXButton", "Sair", &[0]),
    ));
}
