use crossterm::event::{Event, EventStream, KeyEventKind};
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
                    Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => Msg::Key(key),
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
