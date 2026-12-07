//! Shared progress and cancellation for CLI, GUI, and tests.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressStage {
    Scanning,
    Reading,
    Converting,
    Extracting,
    Zipping,
    Writing,
    Verifying,
    Finalizing,
}

impl ProgressStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scanning => "Scanning",
            Self::Reading => "Reading",
            Self::Converting => "Converting",
            Self::Extracting => "Extracting files",
            Self::Zipping => "Compressing ZIP",
            Self::Writing => "Writing",
            Self::Verifying => "Verifying",
            Self::Finalizing => "Finalizing",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressUnit {
    Sectors,
    Bytes,
    Files,
}

#[derive(Clone, Debug)]
pub struct ProgressUpdate {
    pub stage: ProgressStage,
    pub done: u64,
    pub total: Option<u64>,
    pub unit: ProgressUnit,
}

impl ProgressUpdate {
    pub fn fraction(&self) -> Option<f32> {
        self.total
            .filter(|t| *t > 0)
            .map(|t| (self.done.min(t) as f32 / t as f32).clamp(0.0, 1.0))
    }
}

pub trait ProgressSink: Send {
    fn update(&mut self, update: &ProgressUpdate);
    fn warning(&mut self, msg: &str);
}

#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    pub fn reset(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Cloneable handle passed to readers, writers, and exporters.
///
/// Updates are serialized through the sink mutex. Sinks should throttle
/// their own repaint/printing if they are expensive; the core emits at most
/// once per read/write batch.
#[derive(Clone)]
pub struct ProgressHandle {
    sink: Option<Arc<Mutex<Box<dyn ProgressSink>>>>,
    cancel: CancelToken,
}

impl ProgressHandle {
    pub fn new<S: ProgressSink + 'static>(sink: S) -> Self {
        Self {
            sink: Some(Arc::new(Mutex::new(Box::new(sink)))),
            cancel: CancelToken::new(),
        }
    }

    pub fn silent() -> Self {
        Self {
            sink: None,
            cancel: CancelToken::new(),
        }
    }

    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn update(&self, stage: ProgressStage, done: u64, total: Option<u64>, unit: ProgressUnit) {
        let Some(sink) = &self.sink else { return };
        if let Ok(mut sink) = sink.lock() {
            sink.update(&ProgressUpdate {
                stage,
                done,
                total,
                unit,
            });
        }
    }

    pub fn warning(&self, msg: &str) {
        let Some(sink) = &self.sink else { return };
        if let Ok(mut sink) = sink.lock() {
            sink.warning(msg);
        }
    }

    pub fn check_cancelled(&self) -> crate::Result<()> {
        if self.is_cancelled() {
            Err(crate::Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

impl Default for ProgressHandle {
    fn default() -> Self {
        Self::silent()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    struct Recorder {
        updates: Arc<Mutex<Vec<ProgressUpdate>>>,
        warnings: Arc<Mutex<Vec<String>>>,
    }

    impl ProgressSink for Recorder {
        fn update(&mut self, update: &ProgressUpdate) {
            self.updates.lock().unwrap().push(update.clone());
        }
        fn warning(&mut self, msg: &str) {
            self.warnings.lock().unwrap().push(msg.to_string());
        }
    }

    #[test]
    fn reports_updates_warnings_and_cancel() {
        let updates = Arc::new(Mutex::new(Vec::new()));
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let handle = ProgressHandle::new(Recorder {
            updates: updates.clone(),
            warnings: warnings.clone(),
        });
        handle.update(
            ProgressStage::Converting,
            50,
            Some(100),
            ProgressUnit::Sectors,
        );
        handle.warning("careful");
        handle.cancel();
        assert!(handle.is_cancelled());
        assert!(matches!(
            handle.check_cancelled(),
            Err(crate::Error::Cancelled)
        ));
        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].fraction(), Some(0.5));
        assert_eq!(updates[0].unit, ProgressUnit::Sectors);
        assert_eq!(*warnings.lock().unwrap(), vec!["careful"]);
    }

    #[test]
    fn silent_handle_has_no_observer_cost_and_starts_uncancelled() {
        let handle = ProgressHandle::silent();
        handle.update(ProgressStage::Reading, 1, None, ProgressUnit::Bytes);
        handle.warning("ignored");
        assert!(!handle.is_cancelled());
    }
}
