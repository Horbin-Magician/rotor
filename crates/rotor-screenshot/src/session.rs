use crate::monitor::MonitorConfig;
use std::collections::HashSet;

/// Native capture generations are supplied by the runtime's unique operation
/// IDs. Images remain owned by the shell/cache, not by a window entity here.
#[derive(Default)]
pub struct NativeSession {
    phase: NativePhase,
}

#[derive(Default)]
enum NativePhase {
    #[default]
    Idle,
    Capturing(u64),
    Ready {
        id: u64,
        monitor_ids: HashSet<u32>,
    },
}

impl NativeSession {
    pub fn generation(&self) -> Option<u64> {
        match self.phase {
            NativePhase::Idle => None,
            NativePhase::Capturing(id) | NativePhase::Ready { id, .. } => Some(id),
        }
    }
    pub fn begin(&mut self, id: u64) {
        self.phase = NativePhase::Capturing(id);
    }
    pub fn cancel(&mut self) {
        self.phase = NativePhase::Idle;
    }
    pub fn is_capturing(&self, id: u64) -> bool {
        matches!(self.phase, NativePhase::Capturing(current) if current == id)
    }

    pub fn complete(&mut self, id: u64, monitors: &[MonitorConfig]) -> Result<bool, String> {
        if !self.is_capturing(id) {
            return Ok(false);
        }
        let monitor_ids: HashSet<_> = monitors.iter().map(|monitor| monitor.id).collect();
        if monitors.is_empty()
            || monitor_ids.len() != monitors.len()
            || monitors.iter().any(|monitor| {
                monitor.width == 0
                    || monitor.height == 0
                    || !monitor.scale_factor.is_finite()
                    || monitor.scale_factor <= 0.
            })
        {
            self.cancel();
            return Err("Invalid capture monitor topology".into());
        }
        self.phase = NativePhase::Ready { id, monitor_ids };
        Ok(true)
    }

    pub fn is_ready(&self, id: u64, monitor_id: u32) -> bool {
        matches!(&self.phase, NativePhase::Ready { id: current, monitor_ids } if *current == id && monitor_ids.contains(&monitor_id))
    }

    pub fn consume(&mut self, id: u64, monitor_id: u32) -> bool {
        if !self.is_ready(id, monitor_id) {
            return false;
        }
        self.cancel();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::MonitorConfig;

    fn monitor(id: u32) -> MonitorConfig {
        MonitorConfig {
            id,
            x: -1920,
            y: 0,
            width: 1920,
            height: 1080,
            scale_factor: 1.25,
        }
    }

    #[test]
    fn cancelled_or_superseded_native_capture_cannot_become_ready() {
        let mut session = super::NativeSession::default();
        session.begin(1);
        session.begin(2);
        assert!(!session.complete(1, &[monitor(1)]).unwrap());
        assert!(session.is_capturing(2));
        session.cancel();
        assert!(!session.complete(2, &[monitor(1)]).unwrap());
    }

    #[test]
    fn native_selection_is_consumed_once_and_requires_a_captured_monitor() {
        let mut session = super::NativeSession::default();
        session.begin(3);
        assert!(session.complete(3, &[monitor(1), monitor(2)]).unwrap());
        assert!(!session.consume(3, 99));
        assert!(session.consume(3, 2));
        assert!(!session.consume(3, 1));
    }

    #[test]
    fn invalid_or_duplicate_monitors_cancel_the_capture() {
        let mut session = super::NativeSession::default();
        for invalid in [
            vec![],
            vec![monitor(1), monitor(1)],
            vec![MonitorConfig {
                width: 0,
                ..monitor(1)
            }],
            vec![MonitorConfig {
                height: 0,
                ..monitor(1)
            }],
            vec![MonitorConfig {
                scale_factor: f32::NAN,
                ..monitor(1)
            }],
            vec![MonitorConfig {
                scale_factor: 0.,
                ..monitor(1)
            }],
        ] {
            session.begin(4);
            assert!(session.complete(4, &invalid).is_err());
            assert_eq!(session.generation(), None);
        }
    }
}
