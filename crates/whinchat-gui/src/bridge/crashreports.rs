//! The QObject `CrashReports`, a QML singleton beside `App`: the page Settings > Crash reports.
//! Like `App` it owns no state; it mirrors `Core::crash_reports` (see `core::crashreport`).
//! Nothing here sends by itself: `send` is called by the click on "Send" in the review.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        /// `{"allowed","keepLocal","includeHosts","uploadUrl","uploadHost","retentionDays","count"}`.
        #[qproperty(QString, settings_json, cxx_name = "settingsJson")]
        /// `[{"id","timeMs","component","size"}]`, newest first.
        #[qproperty(QString, reports_json, cxx_name = "reportsJson")]
        /// The open review, see `CrashService::review_json`.
        #[qproperty(QString, review_json, cxx_name = "reviewJson")]
        type CrashReports = super::CrashReportsRust;

        #[qinvokable]
        fn init(self: Pin<&mut CrashReports>);
        #[qinvokable]
        #[cxx_name = "setKeepLocal"]
        fn set_keep_local(self: &CrashReports, on: bool);
        #[qinvokable]
        #[cxx_name = "setIncludeHosts"]
        fn set_include_hosts(self: &CrashReports, on: bool);
        #[qinvokable]
        #[cxx_name = "setRetentionDays"]
        fn set_retention_days(self: &CrashReports, days: i32);
        /// Takes the address (or clears it with an empty text); returns the key of the reason it
        /// is refused, `""` when it is taken.
        #[qinvokable]
        #[cxx_name = "setUploadUrl"]
        fn set_upload_url(self: &CrashReports, text: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "openReview"]
        fn open_review(self: &CrashReports, id: &QString) -> bool;
        #[qinvokable]
        #[cxx_name = "closeReview"]
        fn close_review(self: &CrashReports);
        #[qinvokable]
        #[cxx_name = "setField"]
        fn set_field(self: &CrashReports, key: &QString, on: bool);
        /// The bytes of the review as text (for "Copy").
        #[qinvokable]
        #[cxx_name = "reviewText"]
        fn review_text(self: &CrashReports) -> QString;
        #[qinvokable]
        #[cxx_name = "saveReview"]
        fn save_review(self: &CrashReports, path: &QString) -> bool;
        /// The click on "Send": one request with the bytes the review shows.
        #[qinvokable]
        fn send(self: &CrashReports);
        #[qinvokable]
        #[cxx_name = "deleteReport"]
        fn delete_report(self: &CrashReports, id: &QString);
        #[qinvokable]
        #[cxx_name = "deleteAll"]
        fn delete_all(self: &CrashReports);
        /// The interface tells the Qt version it runs on (it goes into a report).
        #[qinvokable]
        #[cxx_name = "setQtVersion"]
        fn set_qt_version(self: &CrashReports, version: &QString);
    }

    impl cxx_qt::Threading for CrashReports {}
}

use core::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;

pub struct CrashReportsRust {
    /// The revision of the service the texts below were made from.
    seen: std::sync::atomic::AtomicU64,
    settings_json: QString,
    reports_json: QString,
    review_json: QString,
}

impl Default for CrashReportsRust {
    fn default() -> Self {
        Self {
            seen: std::sync::atomic::AtomicU64::new(u64::MAX),
            settings_json: QString::default(),
            reports_json: QString::default(),
            review_json: QString::default(),
        }
    }
}

fn service() -> Option<std::sync::Arc<crate::core::crashreport::CrashService>> {
    super::core().and_then(|c| c.crash_reports())
}

impl qobject::CrashReports {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        self.refresh();
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let Some(s) = service() else { return };
        // The texts are made again only when the service says something changed.
        let revision = s.revision();
        if self
            .rust()
            .seen
            .swap(revision, std::sync::atomic::Ordering::AcqRel)
            == revision
        {
            return;
        }
        // Only a changed text is assigned, so the page does not redraw for nothing.
        let (settings, reports, review) = (
            QString::from(&s.settings_json()),
            QString::from(&s.reports_json()),
            QString::from(&s.review_json()),
        );
        if *self.settings_json() != settings {
            self.as_mut().set_settings_json(settings);
        }
        if *self.reports_json() != reports {
            self.as_mut().set_reports_json(reports);
        }
        if *self.review_json() != review {
            self.as_mut().set_review_json(review);
        }
    }

    pub fn set_keep_local(&self, on: bool) {
        if let Some(s) = service() {
            s.set_keep_local(on);
        }
    }

    pub fn set_include_hosts(&self, on: bool) {
        if let Some(s) = service() {
            s.set_include_hosts(on);
        }
    }

    pub fn set_retention_days(&self, days: i32) {
        if let Some(s) = service() {
            s.set_retention_days(u32::try_from(days).unwrap_or(1));
        }
    }

    pub fn set_upload_url(&self, text: &QString) -> QString {
        service().map_or_else(QString::default, |s| {
            QString::from(s.set_upload_url(&text.to_string()))
        })
    }

    pub fn open_review(&self, id: &QString) -> bool {
        service().is_some_and(|s| s.open_review(&id.to_string()))
    }

    pub fn close_review(&self) {
        if let Some(s) = service() {
            s.close_review();
        }
    }

    pub fn set_field(&self, key: &QString, on: bool) {
        if let Some(s) = service() {
            s.set_field(&key.to_string(), on);
        }
    }

    pub fn review_text(&self) -> QString {
        service().map_or_else(QString::default, |s| QString::from(&s.review_text()))
    }

    pub fn save_review(&self, path: &QString) -> bool {
        service().is_some_and(|s| s.save_review(&path.to_string()))
    }

    pub fn send(&self) {
        if let Some(s) = service() {
            s.send();
        }
    }

    pub fn delete_report(&self, id: &QString) {
        if let Some(s) = service() {
            s.delete_report(&id.to_string());
        }
    }

    pub fn delete_all(&self) {
        if let Some(s) = service() {
            s.delete_all_reports();
        }
    }

    pub fn set_qt_version(&self, version: &QString) {
        if let Some(s) = service() {
            s.recorder().set_qt_version(&version.to_string());
        }
    }
}
