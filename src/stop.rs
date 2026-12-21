use std::{
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};

#[derive(Clone, Default)]
pub struct Stop(Arc<(Mutex<bool>, Condvar)>);

impl Stop {
    pub fn request(&self) {
        let (lock, signal) = &*self.0;
        let mut stopped = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !*stopped {
            *stopped = true;
            signal.notify_all();
        }
    }

    pub fn requested(&self) -> bool {
        let (lock, _) = &*self.0;
        *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn wait(&self, timeout: Duration) -> bool {
        let (lock, signal) = &*self.0;
        let stopped = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if *stopped {
            return true;
        }
        if timeout.is_zero() {
            return false;
        }
        let (stopped, _) = signal
            .wait_timeout_while(stopped, timeout, |stopped| !*stopped)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *stopped
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Barrier},
        thread,
        time::{Duration, Instant},
    };

    use super::Stop;

    #[test]
    fn defaults_to_not_requested() {
        let stop = Stop::default();

        assert!(!stop.requested());
        assert!(!stop.wait(Duration::ZERO));
    }

    #[test]
    fn clones_share_the_flag() {
        let stop = Stop::default();
        let clone = stop.clone();

        stop.request();

        assert!(stop.requested());
        assert!(clone.requested());
        assert!(clone.wait(Duration::ZERO));
    }

    #[test]
    fn wait_returns_false_after_timeout() {
        let stop = Stop::default();

        assert!(!stop.wait(Duration::from_millis(15)));
        assert!(!stop.requested());
    }

    #[test]
    fn wait_returns_true_when_requested_before_waiting() {
        let stop = Stop::default();
        stop.request();

        let started = Instant::now();
        assert!(stop.wait(Duration::from_secs(10)));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn request_wakes_all_waiters() {
        let stop = Stop::default();
        let ready = Arc::new(Barrier::new(3));
        let mut handles = Vec::new();

        for _ in 0..2 {
            let stop = stop.clone();
            let ready = Arc::clone(&ready);
            handles.push(thread::spawn(move || {
                ready.wait();
                stop.wait(Duration::from_secs(10))
            }));
        }

        ready.wait();
        thread::sleep(Duration::from_millis(15));
        let started = Instant::now();
        stop.request();

        for handle in handles {
            assert!(handle.join().unwrap());
        }
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
