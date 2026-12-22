//! The real screen of a call: a request to the system's portal, and the pictures after it.
//!
//! The portal is the only way in. On a Wayland session the desktop's own dialog asks the person
//! what to share (a monitor or a window), **every time**; the program names nothing, keeps no
//! token to skip the question and cannot pick for the person. Where there is no such dialog (an X11
//! session, where a program could read the whole root window unasked) the request is refused with
//! [`DeviceError::Refused`] and nothing is captured.
//!
//! [`ScreenLink`] is the connection to the portal and its stream (the real one is Qt Multimedia's
//! screen capture, which runs the portal's `ScreenCast` flow and reads the `PipeWire` stream:
//! `bridge/devices.rs`, `cpp/call_devices.cpp`). [`PortalScreen`] turns a link into the
//! [`ScreenCapture`] the device host opens and closes. Every test uses [`fake::FakePortal`]: no
//! test and no demo ever opens a real screen.
//!
//! The rules, all enforced here and tested with the fake:
//! * `open` asks; nothing is `Live` before the person chose in the portal's dialog.
//! * A dialog that is cancelled, or a stream that ends (the system's own "stop sharing" button,
//!   the shared window closes), is a failure of the screen only: the call goes on.
//! * `close` ends the portal session at once; dropping a screen closes it.

use super::{DeviceError, ScreenCapture, ScreenState, VideoFrame};

/// Where the portal request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// The dialog is open (or the portal has not answered yet).
    Asking,
    /// The person chose and the stream runs.
    Live,
    /// The person closed the dialog without a choice.
    Cancelled,
    /// The portal is missing, the session broke or the stream ended.
    Failed,
}

/// The connection to the portal and the stream it opens.
pub trait ScreenLink: Send {
    /// Whether the portal can be asked here: false for a session without a portal that asks
    /// (X11): the screen is then never captured.
    fn available(&self) -> bool;
    /// Opens a new portal session (`CreateSession`, `SelectSources`, `Start`) without a saved choice, so
    /// the dialog appears. Returns at once.
    fn start(&mut self);
    fn state(&self) -> LinkState;
    /// The newest picture since the last call.
    fn take(&mut self) -> Option<VideoFrame>;
    /// Closes the portal session and the stream, at once.
    fn stop(&mut self);
}

/// A [`ScreenCapture`] over a [`ScreenLink`].
pub struct PortalScreen<L: ScreenLink> {
    link: L,
    open: bool,
}

impl<L: ScreenLink> PortalScreen<L> {
    pub fn new(link: L) -> Self {
        Self { link, open: false }
    }
}

impl<L: ScreenLink> ScreenCapture for PortalScreen<L> {
    fn open(&mut self) -> Result<(), DeviceError> {
        if self.open {
            return Ok(());
        }
        if !self.link.available() {
            return Err(DeviceError::Refused);
        }
        self.link.start();
        self.open = true;
        Ok(())
    }

    fn state(&self) -> ScreenState {
        if !self.open {
            return ScreenState::Closed;
        }
        match self.link.state() {
            LinkState::Live => ScreenState::Live,
            // A broken or cancelled link is reported by `failed`; until the host closes it, it
            // is not shared.
            _ => ScreenState::Asking,
        }
    }

    fn read(&mut self) -> Option<VideoFrame> {
        if self.open && self.link.state() == LinkState::Live {
            self.link.take()
        } else {
            None
        }
    }

    fn failed(&self) -> Option<DeviceError> {
        if !self.open {
            return None;
        }
        match self.link.state() {
            LinkState::Cancelled => Some(DeviceError::Cancelled),
            LinkState::Failed => Some(DeviceError::Failed),
            LinkState::Asking | LinkState::Live => None,
        }
    }

    fn close(&mut self) {
        if self.open {
            self.open = false;
            self.link.stop();
        }
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

impl<L: ScreenLink> Drop for PortalScreen<L> {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
pub mod fake {
    //! A portal that is a script: the test says what the person does in the dialog. Nothing real.

    use std::sync::{Arc, Mutex};

    use super::{LinkState, ScreenLink, VideoFrame};

    /// What the fake portal did, for the tests to ask.
    #[derive(Debug, Default)]
    pub struct Log {
        /// Portal sessions opened (each one shows the dialog).
        pub sessions_opened: u32,
        /// Portal sessions closed again.
        pub sessions_closed: u32,
        /// The portal is not there (an X11 session): nothing may be asked.
        pub unavailable: bool,
        state: Option<LinkState>,
    }

    impl Log {
        /// A session is open now (asked, not yet closed).
        #[must_use]
        pub fn session_is_open(&self) -> bool {
            self.sessions_opened > self.sessions_closed
        }
    }

    /// The test's hand on the fake portal.
    #[derive(Clone, Default)]
    pub struct Control(Arc<Mutex<Log>>);

    impl Control {
        fn with<R>(&self, f: impl FnOnce(&mut Log) -> R) -> R {
            f(&mut self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner))
        }

        /// The portal is missing (X11).
        pub fn set_unavailable(&self) {
            self.with(|l| l.unavailable = true);
        }

        /// The person picks a screen in the dialog.
        pub fn grant(&self) {
            self.with(|l| {
                if l.state == Some(LinkState::Asking) {
                    l.state = Some(LinkState::Live);
                }
            });
        }

        /// The person closes the dialog.
        pub fn cancel(&self) {
            self.with(|l| {
                if l.state == Some(LinkState::Asking) {
                    l.state = Some(LinkState::Cancelled);
                }
            });
        }

        /// The system ends the stream (its own "stop sharing" button, the window closes).
        pub fn end_stream(&self) {
            self.with(|l| {
                if l.state == Some(LinkState::Live) {
                    l.state = Some(LinkState::Failed);
                }
            });
        }

        #[must_use]
        pub fn sessions_opened(&self) -> u32 {
            self.with(|l| l.sessions_opened)
        }

        #[must_use]
        pub fn sessions_closed(&self) -> u32 {
            self.with(|l| l.sessions_closed)
        }

        #[must_use]
        pub fn session_is_open(&self) -> bool {
            self.with(|l| l.session_is_open())
        }
    }

    /// The link the tests give to `PortalScreen`.
    pub struct FakePortal {
        control: Control,
        n: u64,
    }

    impl FakePortal {
        #[must_use]
        pub fn new(control: &Control) -> Self {
            Self {
                control: control.clone(),
                n: 0,
            }
        }
    }

    impl ScreenLink for FakePortal {
        fn available(&self) -> bool {
            !self.control.with(|l| l.unavailable)
        }

        fn start(&mut self) {
            self.control.with(|l| {
                l.sessions_opened += 1;
                l.state = Some(LinkState::Asking);
            });
        }

        fn state(&self) -> LinkState {
            self.control.with(|l| l.state).unwrap_or(LinkState::Failed)
        }

        fn take(&mut self) -> Option<VideoFrame> {
            self.n += 1;
            let (w, h) = (64_u16, 36_u16);
            // A flat grey picture that changes a little each time.
            let mut i420 = vec![128; usize::from(w) * usize::from(h) * 3 / 2];
            i420[0] = (self.n % 200) as u8;
            Some(VideoFrame {
                width: w,
                height: h,
                i420,
            })
        }

        fn stop(&mut self) {
            self.control.with(|l| {
                if l.session_is_open() {
                    l.sessions_closed += 1;
                }
                l.state = None;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Control, FakePortal};
    use super::*;

    fn screen() -> (PortalScreen<FakePortal>, Control) {
        let c = Control::default();
        (PortalScreen::new(FakePortal::new(&c)), c)
    }

    #[test]
    fn nothing_is_taken_before_the_person_chose() {
        let (mut s, c) = screen();
        assert_eq!(s.state(), ScreenState::Closed);
        assert!(s.open().is_ok());
        assert_eq!(s.state(), ScreenState::Asking);
        assert!(s.read().is_none(), "no picture while the dialog is open");
        assert!(c.session_is_open());
        c.grant();
        assert_eq!(s.state(), ScreenState::Live);
        assert!(s.read().is_some_and(|f| f.is_valid()));
    }

    #[test]
    fn a_cancelled_dialog_is_a_failure_of_the_screen_only() {
        let (mut s, c) = screen();
        s.open().unwrap();
        c.cancel();
        assert_eq!(s.failed(), Some(DeviceError::Cancelled));
        assert!(s.read().is_none());
        assert_ne!(s.state(), ScreenState::Live);
        s.close();
        assert!(!c.session_is_open());
    }

    #[test]
    fn a_session_without_a_portal_is_refused_and_asks_nothing() {
        let (mut s, c) = screen();
        c.set_unavailable();
        assert_eq!(s.open(), Err(DeviceError::Refused));
        assert!(!s.is_open());
        assert_eq!(c.sessions_opened(), 0, "the portal was never asked");
        assert!(s.read().is_none());
    }

    #[test]
    fn the_stream_ending_is_reported_and_close_ends_the_session() {
        let (mut s, c) = screen();
        s.open().unwrap();
        c.grant();
        c.end_stream();
        assert_eq!(s.failed(), Some(DeviceError::Failed));
        assert!(s.read().is_none());
        s.close();
        assert_eq!((c.sessions_opened(), c.sessions_closed()), (1, 1));
        // Closing again does nothing more.
        s.close();
        assert_eq!(c.sessions_closed(), 1);
    }

    #[test]
    fn every_share_asks_again() {
        let (mut s, c) = screen();
        s.open().unwrap();
        c.grant();
        s.close();
        assert!(s.open().is_ok());
        assert_eq!(s.state(), ScreenState::Asking, "no choice is remembered");
        assert_eq!(c.sessions_opened(), 2);
    }

    #[test]
    fn dropping_the_screen_closes_the_session() {
        let (mut s, c) = screen();
        s.open().unwrap();
        c.grant();
        drop(s);
        assert!(!c.session_is_open());
    }
}
