//! The QObject `Windows` (a QML singleton) and the list model `WindowMessagesModel`: chats in
//! windows of their own, see docs/windows.md. Like `App` they own no state; they mirror
//! `Core::windows_view` and `Core::window_message_rows`.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!(<QtCore/QAbstractListModel>);
        type QAbstractListModel;
        include!("cxx-qt-lib/qmodelindex.h");
        type QModelIndex = cxx_qt_lib::QModelIndex;
        include!("cxx-qt-lib/qvariant.h");
        type QVariant = cxx_qt_lib::QVariant;
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
        include!("cxx-qt-lib/qhash.h");
        type QHash_i32_QByteArray = cxx_qt_lib::QHash<cxx_qt_lib::QHashPair_i32_QByteArray>;
        include!("cxx-qt-lib/qlist.h");
        type QList_i32 = cxx_qt_lib::QList<i32>;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, state_json, cxx_name = "stateJson")]
        #[qproperty(QString, ids_json, cxx_name = "idsJson")]
        #[qproperty(i32, focused)]
        type Windows = super::WindowsRust;

        #[qinvokable]
        fn init(self: Pin<&mut Windows>);
        /// Opens the conversation in a window, or brings its window to the front.
        #[qinvokable]
        fn open(self: &Windows, account_id: &QString, conv_id: &QString);
        /// The person closed the window.
        #[qinvokable]
        fn close(self: &Windows, id: i32);
        /// The window is the one worked in (`on`), or it was left.
        #[qinvokable]
        #[cxx_name = "setWindowFocus"]
        fn set_focused_window(self: &Windows, id: i32, on: bool);
        #[qinvokable]
        #[cxx_name = "setGeometry"]
        fn set_geometry(self: &Windows, id: i32, x: i32, y: i32, w: i32, h: i32);
        /// The program ends: windows that close from now on are restored at the next start.
        #[qinvokable]
        #[cxx_name = "beginQuit"]
        fn begin_quit(self: &Windows);
    }

    impl cxx_qt::Threading for Windows {}

    extern "RustQt" {
        #[qobject]
        #[base = QAbstractListModel]
        #[qml_element]
        type WindowMessagesModel = super::WindowMessagesModelRust;

        #[cxx_override]
        fn data(self: &WindowMessagesModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &WindowMessagesModel) -> QHash_i32_QByteArray;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &WindowMessagesModel, parent: &QModelIndex) -> i32;
        /// The identity (first role) of a row.
        #[qinvokable]
        #[cxx_name = "idAt"]
        fn id_at(self: &WindowMessagesModel, row: i32) -> QString;
        /// Shows the rows of this window.
        #[qinvokable]
        fn attach(self: Pin<&mut WindowMessagesModel>, id: i32);
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn index(
            self: &WindowMessagesModel,
            row: i32,
            column: i32,
            parent: &QModelIndex,
        ) -> QModelIndex;
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut WindowMessagesModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut WindowMessagesModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut WindowMessagesModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut WindowMessagesModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut WindowMessagesModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut WindowMessagesModel>);
        #[inherit]
        #[qsignal]
        #[cxx_name = "dataChanged"]
        unsafe fn data_changed(
            self: Pin<&mut WindowMessagesModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for WindowMessagesModel {}
    impl cxx_qt::Initialize for WindowMessagesModel {}
}

use core::pin::Pin;
use std::sync::{Mutex, PoisonError};

use cxx_qt::{CxxQtThread, CxxQtType, Threading};
use cxx_qt_lib::{QHash, QHashPair_i32_QByteArray, QList, QModelIndex, QString, QVariant};

use super::models::{at, role_hash, row_data, row_id};
use crate::core::rows::{MsgRow, Op, RowStore};
use crate::core::{Command, WindowCommand};

/// The models that exist now; the singleton refreshes them when the core changed. A model
/// that was destroyed (its thread cannot queue any more) leaves the list.
static LIVE: Mutex<Vec<CxxQtThread<qobject::WindowMessagesModel>>> = Mutex::new(Vec::new());

#[derive(Default)]
pub struct WindowsRust {
    state_json: QString,
    ids_json: QString,
    focused: i32,
}

#[derive(Default)]
pub struct WindowMessagesModelRust {
    window: i32,
    store: RowStore<MsgRow>,
}

fn send(c: WindowCommand) {
    if let Some(core) = super::core() {
        core.dispatch(Command::Window(c));
    }
}

impl qobject::Windows {
    pub fn init(self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh_view);
        self.refresh_view();
    }

    fn refresh_view(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let v = core.windows_view();
        self.as_mut()
            .set_state_json(QString::from(v.state_json.as_str()));
        self.as_mut()
            .set_ids_json(QString::from(v.ids_json.as_str()));
        self.as_mut().set_focused(v.focused);
        let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
        live.retain(|t| t.queue(qobject::WindowMessagesModel::refresh).is_ok());
    }

    pub fn open(&self, account_id: &QString, conv_id: &QString) {
        send(WindowCommand::Open {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
        });
    }

    pub fn close(&self, id: i32) {
        if let Ok(id) = u32::try_from(id) {
            send(WindowCommand::Close(id));
        }
    }

    pub fn set_focused_window(&self, id: i32, on: bool) {
        // 0 is the main window: the person works there.
        if let Ok(id) = u32::try_from(id) {
            send(WindowCommand::Focus { id, on });
        }
    }

    pub fn set_geometry(&self, id: i32, x: i32, y: i32, w: i32, h: i32) {
        if let Ok(id) = u32::try_from(id) {
            send(WindowCommand::Geometry { id, x, y, w, h });
        }
    }

    pub fn begin_quit(&self) {
        send(WindowCommand::BeginQuit);
    }
}

impl cxx_qt::Initialize for qobject::WindowMessagesModel {
    fn initialize(self: Pin<&mut Self>) {
        LIVE.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(self.qt_thread());
    }
}

impl qobject::WindowMessagesModel {
    pub fn row_count(&self, _parent: &QModelIndex) -> i32 {
        at(self.rust().store.rows.len())
    }

    pub fn data(&self, index: &QModelIndex, role: i32) -> QVariant {
        row_data(&self.rust().store, index.row(), role)
    }

    pub fn role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
        role_hash::<MsgRow>()
    }

    pub fn id_at(&self, row: i32) -> QString {
        row_id(&self.rust().store, row)
    }

    pub fn attach(mut self: Pin<&mut Self>, id: i32) {
        self.as_mut().rust_mut().window = id;
        self.refresh();
    }

    /// Takes the core's rows over, as row operations (see `models.rs`).
    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let new = u32::try_from(self.rust().window)
            .map_or_else(|_| Vec::new(), |w| core.window_message_rows(w));
        let ops = self.rust().store.plan(&new);
        let none = QModelIndex::default();
        for op in &ops {
            // SAFETY: each begin call is matched by its end call below, around the one `apply`
            // that changes the rows, and `plan` gives row ranges that are valid for the rows held
            // at that moment (tested in `core::rows`), as Qt's begin/end contract requires.
            unsafe {
                match *op {
                    Op::Reset => self.as_mut().begin_reset_model(),
                    Op::Remove { first, last } => {
                        self.as_mut().begin_remove_rows(&none, at(first), at(last));
                    }
                    Op::Insert { first, last } => {
                        self.as_mut().begin_insert_rows(&none, at(first), at(last));
                    }
                    Op::Changed { .. } => {}
                }
            }
            self.as_mut().rust_mut().store.apply(op, &new);
            // SAFETY: the end call of the begin call above, after the rows changed; a change
            // only names rows that exist now (same contract as above).
            unsafe {
                match *op {
                    Op::Reset => self.as_mut().end_reset_model(),
                    Op::Remove { .. } => self.as_mut().end_remove_rows(),
                    Op::Insert { .. } => self.as_mut().end_insert_rows(),
                    Op::Changed { first, last } => {
                        let top = self.index(at(first), 0, &none);
                        let bottom = self.index(at(last), 0, &none);
                        self.as_mut().data_changed(&top, &bottom, &QList::default());
                    }
                }
            }
        }
    }
}
