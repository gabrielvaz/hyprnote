use std::sync::Arc;

use desktop_runtime::{
    AttachmentId, DocumentSnapshot, HumanId, RuntimeHandle, ServiceError, SessionId,
};
use gpui::FocusHandle;

#[derive(Clone)]
pub struct LaneContext {
    pub runtime: RuntimeHandle,
}

#[derive(Clone)]
pub struct EditorInit {
    pub session_id: SessionId,
    pub document: DocumentSnapshot,
    pub return_focus: FocusHandle,
}

#[derive(Clone, Debug)]
pub enum EditorEvent {
    Dirty {
        session_id: SessionId,
        dirty: bool,
    },
    Saved(DocumentSnapshot),
    SaveFailed {
        session_id: SessionId,
        error: ServiceError,
    },
    OpenLink(Arc<str>),
    OpenAttachment(AttachmentId),
    MentionHuman(HumanId),
}

#[derive(Clone, Debug)]
pub enum MeetingIntent {
    Open(SessionId),
    Start { session_id: SessionId },
    Stop,
}

#[derive(Clone, Debug)]
pub enum MeetingEvent {
    NoteEnhanced(SessionId),
    Recording { session_id: SessionId, active: bool },
    OpenSession(SessionId),
    Failed(ServiceError),
}

#[derive(Clone, Debug)]
pub enum ProductRoute {
    Onboarding,
    Permissions,
    Settings,
    Transcription,
    Intelligence,
    Account,
    Billing,
    CloudSync,
    Share(SessionId),
    Import,
    Export(SessionId),
    Models,
    Integrations,
    Calendar,
}

impl ProductRoute {
    /// Unlocked fork: settings pages open over the workspace, which stays alive underneath
    /// (the note, its recording and live transcript keep running), so they open during a
    /// meeting or with a note still saving. Onboarding, import, export and share work on the
    /// notes themselves and keep the workspace's close checks.
    pub fn overlays_workspace(&self) -> bool {
        matches!(
            self,
            Self::Permissions
                | Self::Settings
                | Self::Transcription
                | Self::Intelligence
                | Self::Account
                | Self::Billing
                | Self::CloudSync
                | Self::Models
                | Self::Integrations
                | Self::Calendar
        )
    }
}

#[derive(Clone, Debug)]
pub enum ProductEvent {
    NavigateWorkspace,
    OpenSession(SessionId),
    Failed(ServiceError),
}

#[derive(Clone, Debug)]
pub enum WorkspaceEvent {
    SessionsDeleted(Arc<[SessionId]>),
    /// A note was renamed outside its open views, which reload its title.
    SessionRenamed(SessionId),
    AttachFile(SessionId),
    OpenEditor {
        session_id: SessionId,
        document: DocumentSnapshot,
    },
    Meeting(MeetingIntent),
    Product(ProductRoute),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_pages_overlay_the_workspace_but_note_flows_do_not() {
        assert!(ProductRoute::Settings.overlays_workspace());
        assert!(ProductRoute::Transcription.overlays_workspace());
        assert!(ProductRoute::Calendar.overlays_workspace());
        assert!(!ProductRoute::Onboarding.overlays_workspace());
        assert!(!ProductRoute::Import.overlays_workspace());
        let session = SessionId("note".into());
        assert!(!ProductRoute::Export(session.clone()).overlays_workspace());
        assert!(!ProductRoute::Share(session).overlays_workspace());
    }
}
