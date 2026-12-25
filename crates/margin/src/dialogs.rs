//! What the file dialogs report when they cannot open.
//!
//! On Linux the dialogs come from the desktop's portal. A desktop without one answers with an
//! error, and the app goes on without a dialog. Each place that opens a dialog calls
//! [`log_failure`] with the answer, so the log has one line saying why nothing appeared.

use futures::channel::oneshot::Canceled;

/// Logs `result` when the dialog could not open. A cancelled dialog is not a failure.
pub fn log_failure<T>(result: &Result<anyhow::Result<T>, Canceled>) {
    match result {
        Ok(Err(err)) => log::warn!("the file dialog did not open: {err:#}"),
        Err(Canceled) => log::warn!("the file dialog did not answer"),
        Ok(Ok(_)) => {}
    }
}
