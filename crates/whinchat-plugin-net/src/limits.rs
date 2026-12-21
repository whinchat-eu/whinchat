//! How often a plugin may make requests: a sliding window per plugin, and caps on the
//! requests under way (per plugin and in all). A plugin that cannot be stopped from asking
//! would otherwise turn the application into a request cannon.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Requests one plugin may start in `window`.
    pub per_window: usize,
    pub window: Duration,
    /// Requests of one plugin under way at the same time.
    pub per_plugin_in_flight: usize,
    /// Requests of all plugins under way at the same time.
    pub total_in_flight: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_window: 30,
            window: Duration::from_secs(60),
            per_plugin_in_flight: 2,
            total_in_flight: 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denied {
    /// Too many requests in the window.
    Rate,
    /// Too many under way.
    Busy,
}

#[derive(Default)]
struct One {
    started: VecDeque<Instant>,
    in_flight: usize,
}

#[derive(Default)]
struct State {
    plugins: HashMap<String, One>,
    total: usize,
}

pub struct Gate {
    limits: Limits,
    state: Mutex<State>,
}

/// A request that may run; the slot is free again when it is dropped.
pub struct Permit {
    gate: Arc<Gate>,
    plugin: String,
}

impl Gate {
    pub fn new(limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            limits,
            state: Mutex::new(State::default()),
        })
    }

    /// Admits one request of `plugin` at time `now`, or says why not. A refused request does
    /// not count against the window.
    pub fn enter(self: &Arc<Self>, plugin: &str, now: Instant) -> Result<Permit, Denied> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let l = self.limits;
        // Forget what left the window, and plugins that are idle.
        st.plugins.retain(|_, o| {
            while o
                .started
                .front()
                .is_some_and(|t| now.saturating_duration_since(*t) >= l.window)
            {
                o.started.pop_front();
            }
            o.in_flight > 0 || !o.started.is_empty()
        });
        if st.total >= l.total_in_flight {
            return Err(Denied::Busy);
        }
        let one = st.plugins.entry(plugin.to_string()).or_default();
        if one.in_flight >= l.per_plugin_in_flight {
            return Err(Denied::Busy);
        }
        if one.started.len() >= l.per_window {
            return Err(Denied::Rate);
        }
        one.started.push_back(now);
        one.in_flight += 1;
        st.total += 1;
        Ok(Permit {
            gate: self.clone(),
            plugin: plugin.to_string(),
        })
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut st = self
            .gate
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        st.total = st.total.saturating_sub(1);
        if let Some(o) = st.plugins.get_mut(&self.plugin) {
            o.in_flight = o.in_flight.saturating_sub(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> Arc<Gate> {
        Gate::new(Limits {
            per_window: 3,
            window: Duration::from_secs(60),
            per_plugin_in_flight: 2,
            total_in_flight: 3,
        })
    }

    #[test]
    fn the_window_slides() {
        let g = small();
        let t0 = Instant::now();
        for i in 0..3 {
            // Finished at once, so only the window counts.
            drop(g.enter("p", t0 + Duration::from_secs(i * 10)).unwrap());
        }
        assert_eq!(
            g.enter("p", t0 + Duration::from_secs(30)).err(),
            Some(Denied::Rate)
        );
        // Another plugin has its own window.
        drop(g.enter("q", t0 + Duration::from_secs(30)).unwrap());
        // The first request leaves the window after 60 s.
        drop(g.enter("p", t0 + Duration::from_secs(60)).unwrap());
        assert_eq!(
            g.enter("p", t0 + Duration::from_secs(61)).err(),
            Some(Denied::Rate)
        );
        drop(g.enter("p", t0 + Duration::from_secs(70)).unwrap());
    }

    #[test]
    fn requests_under_way_are_capped_per_plugin_and_in_all() {
        let g = small();
        let t = Instant::now();
        let a = g.enter("p", t).unwrap();
        let _b = g.enter("p", t).unwrap();
        assert_eq!(g.enter("p", t).err(), Some(Denied::Busy));
        let _c = g.enter("q", t).unwrap();
        assert_eq!(g.enter("r", t).err(), Some(Denied::Busy), "three in all");
        drop(a);
        // A refused request used no slot and no window.
        let _d = g.enter("r", t).unwrap();
    }

    #[test]
    fn a_refused_request_does_not_use_the_window() {
        let g = small();
        let t = Instant::now();
        let (a, b) = (g.enter("p", t).unwrap(), g.enter("p", t).unwrap());
        for _ in 0..10 {
            assert_eq!(g.enter("p", t).err(), Some(Denied::Busy));
        }
        drop((a, b));
        let _c = g.enter("p", t).unwrap(); // the third of three
        assert_eq!(g.enter("p", t).err(), Some(Denied::Rate));
    }
}
