use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::StreamExt;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::app::msg::Msg;

/// Owns the crossterm `EventStream`. It can be stopped so that nothing reads
/// stdin while another program (Claude) has the terminal.
pub struct InputTask {
    cancel: CancellationToken,
    handle: JoinHandle<()>,
}

impl InputTask {
    pub fn start(tx: UnboundedSender<Msg>) -> Self {
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let handle = tokio::spawn(async move {
            let mut events = EventStream::new();
            loop {
                let event = tokio::select! {
                    _ = token.cancelled() => return,
                    event = events.next() => event,
                };
                let msg = match event {
                    Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                        Msg::Key(normalize(key))
                    }
                    Some(Ok(Event::Mouse(mouse))) => Msg::Mouse(mouse),
                    Some(Ok(Event::Resize(..))) => Msg::Resize,
                    Some(Ok(Event::Paste(text))) => Msg::Paste(text),
                    Some(Ok(other)) => {
                        tracing::trace!(event = ?other, "terminal event ignored");
                        continue;
                    }
                    // Reading only fails or ends once the terminal is gone.
                    Some(Err(err)) => {
                        tracing::warn!(%err, "terminal input failed, quitting");
                        super::tui::detach();
                        Msg::Quit
                    }
                    None => {
                        super::tui::detach();
                        Msg::Quit
                    }
                };
                let quit = matches!(msg, Msg::Quit);
                if tx.send(msg).is_err() || quit {
                    return;
                }
            }
        });
        Self { cancel, handle }
    }

    /// Waits for the task to finish so the `EventStream` is dropped on return.
    pub async fn stop(self) {
        self.cancel.cancel();
        let _ = self.handle.await;
    }
}

/// The kitty keyboard protocol reports Shift+Tab as `Tab` with Shift, where
/// the legacy encoding sends `BackTab`. Kanso's keymap and the keys it types
/// into Claude (mode cycling) expect `BackTab`, so it is put back.
fn normalize(key: KeyEvent) -> KeyEvent {
    if key.code == KeyCode::Tab && key.modifiers.contains(KeyModifiers::SHIFT) {
        let mut key = key;
        key.code = KeyCode::BackTab;
        key.modifiers.remove(KeyModifiers::SHIFT);
        return key;
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_tab_becomes_back_tab() {
        let shift_tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT);
        assert_eq!(normalize(shift_tab).code, KeyCode::BackTab);
        assert!(!normalize(shift_tab).modifiers.contains(KeyModifiers::SHIFT));

        // Plain Tab and Shift+Enter are left as they are.
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(normalize(tab).code, KeyCode::Tab);
        let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
        assert_eq!(normalize(shift_enter), shift_enter);
    }
}
