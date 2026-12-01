fn main() {
    let inspections = detect::inspect_meeting_accessibility();
    if inspections.is_empty() {
        println!("no meeting apps reported an AX inspection");
        return;
    }

    for inspection in &inspections {
        println!(
            "=== inspect {} ({}) pid={} ===",
            inspection.app.name, inspection.app.id, inspection.pid
        );
        println!(
            "trusted={} platform={:?} surface={:?} title={:?}",
            inspection.accessibility_trusted,
            inspection.platform,
            inspection.surface,
            inspection.window_title
        );
        println!(
            "active_call={} remote_screen_share={}",
            inspection.active_call, inspection.remote_screen_share
        );
        if inspection.warnings.is_empty() {
            println!("warnings: none");
        } else {
            println!("warnings:");
            for warning in &inspection.warnings {
                println!("  - {warning}");
            }
        }
        if inspection.surface == detect::MeetingSurface::Web {
            println!("browser ax:");
            for line in detect::describe_browser_ax(inspection.pid) {
                println!("  {line}");
            }
        }

        // Unlocked fork: with ANLG_AX_DUMP=1, every label the app exposes.
        if std::env::var_os("ANLG_AX_DUMP").is_some() {
            for line in detect::dump_meeting_ax_labels(&[inspection.app.id.clone()]) {
                println!("  ax {line}");
            }
        }
        // Unlocked fork: who the app shows speaking, as the recorder's speaker timeline reads it.
        for speakers in detect::inspect_meeting_active_speakers(&[inspection.app.id.clone()]) {
            println!(
                "speaking platform={:?} others={:?} self={:?}",
                speakers.platform, speakers.names, speakers.self_names
            );
        }

        let capture = detect::capture_meeting_chat_messages(vec![inspection.app.id.clone()]);
        println!(
            "--- capture platform={:?} surface={:?} context={:?} messages={} ---",
            capture.platform,
            capture.surface,
            capture.context_id,
            capture.messages.len()
        );
        for message in &capture.messages {
            println!(
                "  [{:?}] {} at {:?}: {} links={:?}",
                message.direction,
                message.sender.as_deref().unwrap_or("?"),
                message.timestamp,
                message.text,
                message.links
            );
        }
        for warning in &capture.warnings {
            println!("  capture warning: {warning}");
        }
        println!();
    }
}
