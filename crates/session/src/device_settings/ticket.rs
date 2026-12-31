//! One completion per submitted setting. No session lock is held while awaiting.
use super::{Result, SettingAcknowledgement, not_ready};
use futures_channel::oneshot;
use std::sync::{Arc, Mutex};

#[derive(Debug)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Object))]
pub struct SettingTicket {
    label: &'static str,
    sender: Mutex<Option<oneshot::Sender<SettingAcknowledgement>>>,
    receiver: Mutex<Option<oneshot::Receiver<SettingAcknowledgement>>>,
}

impl SettingTicket {
    pub(super) fn new(label: &'static str) -> Arc<Self> {
        let (sender, receiver) = oneshot::channel();
        Arc::new(Self {
            label,
            sender: Mutex::new(Some(sender)),
            receiver: Mutex::new(Some(receiver)),
        })
    }

    fn deliver(&self, ack: SettingAcknowledgement) {
        let sender = self.sender.lock().unwrap().take();
        if let Some(sender) = sender {
            let _ = sender.send(ack);
        }
    }

    fn fail(&self, error: &str) {
        self.deliver(SettingAcknowledgement {
            label: self.label.into(),
            ok: false,
            receive_flag: None,
            error: Some(error.into()),
        });
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl SettingTicket {
    /// Await exactly once. Firmware refusal and timeout have ok=false.
    pub async fn await_result(&self) -> Result<SettingAcknowledgement> {
        let receiver = self
            .receiver
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| not_ready("This setting result was already claimed"))?;
        receiver
            .await
            .map_err(|_| not_ready("G2 setting owner closed"))
    }

    /// Discard a queued request. An already dispatched write cannot be recalled.
    /// Its eventual notification still updates the session's device readback.
    pub fn cancel(&self) {
        self.fail("G2 setting cancelled");
    }
}

/// Queue ownership is independent from the Kotlin/Swift handle lifetime.
#[derive(Debug)]
pub(super) struct PendingSetting(pub(super) Arc<SettingTicket>);

impl PendingSetting {
    pub(super) fn pending(&self) -> bool {
        self.0
            .sender
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|tx| !tx.is_canceled())
    }

    pub(super) fn complete(self, ack: SettingAcknowledgement) {
        self.0.deliver(ack);
    }
}

impl Drop for PendingSetting {
    fn drop(&mut self) {
        self.0.fail("G2 setting cancelled before completion");
    }
}
