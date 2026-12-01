use super::{AxNode, MeetingPlatform};

pub(super) fn node_text(
    role: &Option<String>,
    title: &Option<String>,
    value: &Option<String>,
    description: &Option<String>,
    placeholder: &Option<String>,
) -> String {
    [role, title, value, description, placeholder]
        .into_iter()
        .filter_map(|v| v.as_deref())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(super) fn searchable_node_text(
    role: &Option<String>,
    title: &Option<String>,
    value: &Option<String>,
    description: &Option<String>,
    placeholder: &Option<String>,
    settable_value: bool,
) -> String {
    let hidden_value = None;
    node_text(
        role,
        title,
        if settable_value || is_text_input_role(role) {
            &hidden_value
        } else {
            value
        },
        description,
        placeholder,
    )
}

pub(super) fn is_text_input_role(role: &Option<String>) -> bool {
    matches!(
        role.as_deref(),
        Some("AXTextArea") | Some("AXTextField") | Some("AXSecureTextField")
    )
}

pub(super) fn node_needs_bounds(
    role: &Option<String>,
    settable_value: bool,
    title: Option<&str>,
) -> bool {
    settable_value
        || matches!(
            role.as_deref(),
            Some("AXButton")
                | Some("AXMenuItem")
                | Some("AXPopUpButton")
                | Some("AXTextArea")
                | Some("AXTextField")
                | Some("AXSecureTextField")
                | Some("AXComboBox")
        )
        || (role.as_deref() == Some("AXStaticText")
            && title.is_some_and(|title| {
                title
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("write a message to ")
            }))
}

pub(super) fn node_labels(node: &AxNode) -> impl Iterator<Item = &str> {
    [
        node.title.as_deref(),
        node.placeholder.as_deref(),
        node.description.as_deref(),
        (!node.settable_value && !is_text_input_role(&node.role))
            .then_some(node.value.as_deref())
            .flatten(),
    ]
    .into_iter()
    .flatten()
}

pub(super) fn node_has_positive_bounds(node: &AxNode) -> bool {
    node.bounds
        .as_ref()
        .is_some_and(|bounds| bounds.width > 0.0 && bounds.height > 0.0)
}

/// Lowercases a label, unifies apostrophes and drops the accents Portuguese, Italian and Spanish
/// use, so one comparison covers "Reunião"/"reuniao" or "Sair da reunião"/"sair da reuniao".
pub(super) fn fold_label(label: &str) -> String {
    label
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            '\u{2019}' | '\u{2018}' => '\'',
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            '\u{a0}' => ' ',
            other => other,
        })
        .collect()
}

// Labels below are folded (see `fold_label`): lowercase, no accents. Each list holds the English
// label first, then Brazilian Portuguese, Italian and Spanish.

const GOOGLE_MEET_LEAVE: &[&str] = &[
    "leave call",
    "sair da chamada",
    "abbandona la chiamata",
    "abbandona chiamata",
    "salir de la llamada",
];

const GOOGLE_MEET_CONTROLS: &[&str] = &[
    "turn on microphone",
    "turn off microphone",
    "turn on camera",
    "turn off camera",
    "present now",
    "ativar microfone",
    "desativar microfone",
    "ativar camera",
    "desativar camera",
    "apresentar agora",
    "attiva microfono",
    "disattiva microfono",
    "attiva videocamera",
    "disattiva videocamera",
    "presenta ora",
    "activar microfono",
    "desactivar microfono",
    "activar camara",
    "desactivar camara",
    "presentar ahora",
];

/// Teams' hang-up button in a call (1:1 and group calls).
const TEAMS_HANG_UP: &[&str] = &["hang up", "desligar", "riaggancia", "colgar"];

/// Teams' meeting "Leave" button. Alone it is not enough: chats and channels can show a Leave
/// action too, so it only counts next to the meeting controls toolbar or the meeting chat.
const TEAMS_LEAVE: &[&str] = &["leave", "sair", "abbandona", "esci", "salir"];

const TEAMS_MEETING_SURFACE: &[&str] = &[
    "meeting controls",
    "calling controls",
    "meeting chat",
    "controles de reuniao",
    "controles da reuniao",
    "controles de chamada",
    "controles da chamada",
    "chat da reuniao",
    "chat de reuniao",
    "controlli riunione",
    "controlli della riunione",
    "controlli chiamata",
    "controlli della chiamata",
    "chat della riunione",
    "chat riunione",
    "controles de reunion",
    "controles de la reunion",
    "controles de llamada",
    "controles de la llamada",
    "chat de la reunion",
    "chat de reunion",
];

const TEAMS_CONTROLS: &[&str] = &[
    "mute microphone",
    "unmute microphone",
    "turn camera on",
    "turn camera off",
    "ativar microfone",
    "desativar microfone",
    "ativar camera",
    "desativar camera",
    "attiva microfono",
    "disattiva microfono",
    "attiva fotocamera",
    "disattiva fotocamera",
    "activar microfono",
    "desactivar microfono",
    "activar camara",
    "desactivar camara",
];

const ZOOM_LEAVE: &[&str] = &[
    "leave",
    "leave meeting",
    "end meeting",
    "sair",
    "sair da reuniao",
    "encerrar",
    "encerrar reuniao",
    "esci",
    "abbandona",
    "abbandona riunione",
    "lascia la riunione",
    "termina",
    "termina riunione",
    "salir",
    "salir de la reunion",
    "finalizar",
    "finalizar reunion",
];

const ZOOM_CONTROLS: &[&str] = &[
    "mute my audio",
    "unmute my audio",
    "desativar meu audio",
    "ativar meu audio",
    "disattiva il mio audio",
    "riattiva il mio audio",
    "silenciar mi audio",
    "reactivar mi audio",
];

const SLACK_LEAVE: &[&str] = &["leave huddle", "end huddle"];

const DISCORD_DISCONNECT: &[&str] = &["disconnect", "desconectar", "disconnetti"];

/// Discord's voice status text, shown only while connected to a voice channel.
const DISCORD_VOICE_CONNECTED: &[&str] = &["voice connected", "voz conectada", "voce connessa"];

const WEBEX_LEAVE: &[&str] = &[
    "leave meeting",
    "end meeting",
    "leave meeting or end meeting for everyone",
    "sair da reuniao",
    "encerrar reuniao",
    "abbandona riunione",
    "lascia la riunione",
    "termina riunione",
    "salir de la reunion",
    "abandonar la reunion",
    "finalizar reunion",
    "terminar reunion",
];

const WEBEX_CONTROLS: &[&str] = &[
    "mute me",
    "unmute me",
    "desativar meu audio",
    "ativar meu audio",
    "disattiva il mio audio",
    "riattiva il mio audio",
    "silenciarme",
    "reactivar mi audio",
];

fn label_in(label: &str, list: &[&str]) -> bool {
    list.contains(&label)
}

pub(super) fn is_teams_leave_label(label: &str) -> bool {
    label_in(&fold_label(label), TEAMS_LEAVE)
}

pub(super) fn is_discord_voice_connected_label(label: &str) -> bool {
    label_in(&fold_label(label), DISCORD_VOICE_CONNECTED)
}

pub(super) fn is_platform_meeting_control(platform: &MeetingPlatform, node: &AxNode) -> bool {
    if !matches!(
        node.role.as_deref(),
        Some("AXButton") | Some("AXMenuItem") | Some("AXPopUpButton")
    ) || node.enabled == Some(false)
    {
        return false;
    }

    node_labels(node).any(|label| {
        let label = fold_label(label);
        let label = label.as_str();
        match platform {
            MeetingPlatform::GoogleMeet => {
                label_in(label, GOOGLE_MEET_LEAVE) || label_in(label, GOOGLE_MEET_CONTROLS)
            }
            MeetingPlatform::MicrosoftTeams => {
                label_in(label, TEAMS_HANG_UP) || label_in(label, TEAMS_CONTROLS)
            }
            MeetingPlatform::Zoom => {
                // A bare "Leave"/"Sair" is too generic to classify a page as Zoom on its own.
                (label_in(label, ZOOM_LEAVE) && label.contains(' '))
                    || label_in(label, ZOOM_CONTROLS)
            }
            MeetingPlatform::Slack => label == "leave huddle",
            MeetingPlatform::Discord => label_in(label, DISCORD_DISCONNECT),
            MeetingPlatform::Webex => {
                label_in(label, WEBEX_LEAVE) || label_in(label, WEBEX_CONTROLS)
            }
            MeetingPlatform::Unknown => false,
        }
    })
}

pub(super) fn is_platform_active_call_control(platform: &MeetingPlatform, node: &AxNode) -> bool {
    if !matches!(
        node.role.as_deref(),
        Some("AXButton") | Some("AXMenuItem") | Some("AXPopUpButton")
    ) || node.enabled == Some(false)
        || !node_has_positive_bounds(node)
    {
        return false;
    }

    node_labels(node).any(|label| {
        let label = fold_label(label);
        let label = label.as_str();
        match platform {
            MeetingPlatform::GoogleMeet => label_in(label, GOOGLE_MEET_LEAVE),
            MeetingPlatform::MicrosoftTeams => label_in(label, TEAMS_HANG_UP),
            MeetingPlatform::Zoom => label_in(label, ZOOM_LEAVE),
            MeetingPlatform::Slack => label_in(label, SLACK_LEAVE),
            MeetingPlatform::Webex => label_in(label, WEBEX_LEAVE),
            MeetingPlatform::Discord | MeetingPlatform::Unknown => false,
        }
    })
}

pub(super) fn nodes_show_remote_screen_share(nodes: &[AxNode]) -> bool {
    nodes.iter().any(|node| {
        node_labels(node).any(label_indicates_remote_screen_share) || is_remote_share_control(node)
    })
}

/// Controls a meeting only offers while someone else's screen is on the stage: Teams' "Take
/// control" (the presenter's own toolbar shows "Give control" instead) and Zoom's "Request remote
/// control".
const REMOTE_SHARE_CONTROLS: &[&str] = &[
    "take control",
    "request control",
    "request remote control",
    "assumir o controle",
    "assumir controle",
    "solicitar controle",
    "solicitar controle remoto",
    "assumi il controllo",
    "richiedi il controllo",
    "richiedi controllo remoto",
    "tomar el control",
    "solicitar control",
    "solicitar control remoto",
];

fn is_remote_share_control(node: &AxNode) -> bool {
    matches!(
        node.role.as_deref(),
        Some("AXButton") | Some("AXMenuItem") | Some("AXPopUpButton")
    ) && node.enabled != Some(false)
        && node_labels(node).any(|label| label_in(&fold_label(label), REMOTE_SHARE_CONTROLS))
}

/// Starts of labels that describe our own share or a share control ("You are presenting",
/// "Stop sharing", "Share screen", "Parar de apresentar", "Stai presentando"…).
const OWN_SHARE_OR_CONTROL_PREFIXES: &[&str] = &[
    "you are ",
    "you're ",
    "stop ",
    "share ",
    "present ",
    // pt-BR
    "voce ",
    "parar ",
    "interromper ",
    "deixar de ",
    "compartilhar ",
    "apresentar ",
    // it
    "stai ",
    "tu ",
    "interrompi ",
    "smetti ",
    "condividi ",
    "presenta ",
    // es
    "estas ",
    "usted ",
    "detener ",
    "dejar de ",
    "compartir ",
    "presentar ",
];

/// "<name> is presenting" and the like: a name has to come first, so a bare "Está apresentando"
/// (Teams' own-share banner in the formal voice) does not match.
const REMOTE_SHARE_INFIXES: &[&str] = &[
    " is presenting",
    " is sharing",
    " is screen sharing",
    " esta apresentando",
    " esta compartilhando",
    " sta presentando",
    " sta condividendo",
    " esta presentando",
    " esta compartiendo",
];

/// Zoom's "You are viewing <name>'s screen" in other languages, which names the presenter after
/// the verb and so starts with an own-share-looking word.
const VIEWING_VERBS: &[&str] = &[
    "viewing",
    "visualizando",
    "vendo",
    "visualizzando",
    "guardando",
    "viendo",
];

const SCREEN_OF: &[&str] = &[
    "tela de ",
    "tela do ",
    "tela da ",
    "schermo di ",
    "pantalla de ",
];

/// New Teams labels the shared-content stage "Content shared by <name>" (the stage itself is a
/// "Shared content view" group with only the presenter's name drawn on it).
const CONTENT_SHARED_BY: &[&str] = &[
    "content shared by ",
    "conteudo compartilhado por ",
    "contenuto condiviso da ",
    "contenido compartido por ",
];

const OWN_SHARER_NAMES: &[&str] = &["you", "me", "voce", "mim", "te", "tu", "ti", "usted"];

// Someone else's share is what the meeting window shows; our own share only
// shows a "you are presenting" placeholder, so it is not worth capturing.
pub(super) fn label_indicates_remote_screen_share(label: &str) -> bool {
    let label = fold_label(label);
    let label = label
        .strip_suffix(", selected")
        .or_else(|| label.strip_suffix(", selecionado"))
        .or_else(|| label.strip_suffix(", selezionato"))
        .or_else(|| label.strip_suffix(", seleccionado"))
        .unwrap_or(&label);
    if label.is_empty() || label.len() > 160 {
        return false;
    }
    // Unlocked fork: "meet.google.com is sharing your screen" is the browser telling us that we
    // are the presenter.
    if super::local_share::browser_share_indicator_platform(label).is_some() {
        return false;
    }
    let views_someones_screen = VIEWING_VERBS.iter().any(|verb| label.contains(verb))
        && (label.contains("'s screen") || SCREEN_OF.iter().any(|of| label.contains(of)));
    if OWN_SHARE_OR_CONTROL_PREFIXES
        .iter()
        .any(|prefix| label.starts_with(prefix))
        && !views_someones_screen
    {
        return false;
    }

    if let Some(sharer) = CONTENT_SHARED_BY
        .iter()
        .find_map(|prefix| label.strip_prefix(prefix))
    {
        let sharer = sharer.trim();
        return !sharer.is_empty() && !OWN_SHARER_NAMES.contains(&sharer);
    }

    views_someones_screen
        || REMOTE_SHARE_INFIXES.iter().any(|infix| label.contains(infix))
        || label.ends_with("(presentation)")
        || label.ends_with("(apresentacao)")
        || label.ends_with("(presentazione)")
        || label.ends_with("(presentacion)")
        || label.ends_with("'s screen")
        // "Tela de Ana", "Schermo di Marco", "Pantalla de Ana"; "Sua tela" or "Il tuo schermo"
        // (our own) do not start this way.
        || SCREEN_OF
            .iter()
            .any(|of| label.starts_with(of) && label.len() > of.len())
        // Zoom: "Compartilhamento de tela de Ana", "Condivisione schermo di Marco".
        || label.contains("compartilhamento de tela de ")
        || label.contains("condivisione schermo di ")
        || label.contains("condivisione dello schermo di ")
}

pub(super) fn teams_has_active_call_evidence(nodes: &[AxNode]) -> bool {
    let has_leave = nodes.iter().any(|node| {
        matches!(node.role.as_deref(), Some("AXButton") | Some("AXMenuItem"))
            && node.enabled != Some(false)
            && node_has_positive_bounds(node)
            && node_labels(node).any(is_teams_leave_label)
    });
    let has_meeting_surface = nodes.iter().any(|node| {
        node_labels(node).any(|label| label_in(&fold_label(label), TEAMS_MEETING_SURFACE))
    });

    has_leave && has_meeting_surface
}
