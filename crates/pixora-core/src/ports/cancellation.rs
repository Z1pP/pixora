//! Cooperative cancellation port.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::util::{CoreError, CoreResult};

/// Cheaply cloneable cancellation flag shared between a caller and workers.
#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    /// Creates a fresh, non-cancelled token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation. All clones observe the flag immediately.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Returns `true` once [`CancelToken::cancel`] has been called.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Returns `Err(CoreError(CANCELLED))` if cancellation was requested.
    pub fn check(&self) -> CoreResult<()> {
        if self.is_cancelled() {
            Err(CoreError::cancelled())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::ErrorCode;

    #[test]
    fn cancel_is_shared_between_clones() {
        let token = CancelToken::new();
        let worker = token.clone();
        assert!(!token.is_cancelled());
        assert!(token.check().is_ok());
        token.cancel();
        assert!(worker.is_cancelled());
        let err = worker.check().unwrap_err();
        assert_eq!(err.code, ErrorCode::Cancelled);
        // Cancellation is idempotent.
        worker.cancel();
        assert!(token.is_cancelled());
    }
}
