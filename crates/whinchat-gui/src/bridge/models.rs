//! The list models of the contract: `QAbstractListModel` singletons that
//! mirror the rows the core computes. A refresh compares the held rows with
//! the core's and tells Qt about the differences (rows inserted, removed,
//! changed), so views keep their scroll position and selection.
//!
//! The bridge below is the same seven times; the Rust side is one macro.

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
        #[base = QAbstractListModel]
        #[qml_element]
        #[qml_singleton]
        type AccountsModel = super::AccountsModelRust;

        #[cxx_override]
        fn data(self: &AccountsModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &AccountsModel) -> QHash_i32_QByteArray;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &AccountsModel, parent: &QModelIndex) -> i32;
        /// The identity (first role) of a row, for the screenshot hook.
        #[qinvokable]
        #[cxx_name = "idAt"]
        fn id_at(self: &AccountsModel, row: i32) -> QString;
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn index(self: &AccountsModel, row: i32, column: i32, parent: &QModelIndex) -> QModelIndex;
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut AccountsModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut AccountsModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut AccountsModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut AccountsModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut AccountsModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut AccountsModel>);
        #[inherit]
        #[qsignal]
        #[cxx_name = "dataChanged"]
        unsafe fn data_changed(
            self: Pin<&mut AccountsModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for AccountsModel {}
    impl cxx_qt::Initialize for AccountsModel {}

    extern "RustQt" {
        #[qobject]
        #[base = QAbstractListModel]
        #[qml_element]
        #[qml_singleton]
        type AreasModel = super::AreasModelRust;

        #[cxx_override]
        fn data(self: &AreasModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &AreasModel) -> QHash_i32_QByteArray;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &AreasModel, parent: &QModelIndex) -> i32;
        /// The identity (first role) of a row, for the screenshot hook.
        #[qinvokable]
        #[cxx_name = "idAt"]
        fn id_at(self: &AreasModel, row: i32) -> QString;
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn index(self: &AreasModel, row: i32, column: i32, parent: &QModelIndex) -> QModelIndex;
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut AreasModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut AreasModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut AreasModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut AreasModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut AreasModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut AreasModel>);
        #[inherit]
        #[qsignal]
        #[cxx_name = "dataChanged"]
        unsafe fn data_changed(
            self: Pin<&mut AreasModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for AreasModel {}
    impl cxx_qt::Initialize for AreasModel {}

    extern "RustQt" {
        #[qobject]
        #[base = QAbstractListModel]
        #[qml_element]
        #[qml_singleton]
        type ConversationsModel = super::ConversationsModelRust;

        #[cxx_override]
        fn data(self: &ConversationsModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &ConversationsModel) -> QHash_i32_QByteArray;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &ConversationsModel, parent: &QModelIndex) -> i32;
        /// The identity (first role) of a row, for the screenshot hook.
        #[qinvokable]
        #[cxx_name = "idAt"]
        fn id_at(self: &ConversationsModel, row: i32) -> QString;
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn index(
            self: &ConversationsModel,
            row: i32,
            column: i32,
            parent: &QModelIndex,
        ) -> QModelIndex;
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut ConversationsModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut ConversationsModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut ConversationsModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut ConversationsModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut ConversationsModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut ConversationsModel>);
        #[inherit]
        #[qsignal]
        #[cxx_name = "dataChanged"]
        unsafe fn data_changed(
            self: Pin<&mut ConversationsModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for ConversationsModel {}
    impl cxx_qt::Initialize for ConversationsModel {}

    extern "RustQt" {
        #[qobject]
        #[base = QAbstractListModel]
        #[qml_element]
        #[qml_singleton]
        type MessagesModel = super::MessagesModelRust;

        #[cxx_override]
        fn data(self: &MessagesModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &MessagesModel) -> QHash_i32_QByteArray;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &MessagesModel, parent: &QModelIndex) -> i32;
        /// The identity (first role) of a row, for the screenshot hook.
        #[qinvokable]
        #[cxx_name = "idAt"]
        fn id_at(self: &MessagesModel, row: i32) -> QString;
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn index(self: &MessagesModel, row: i32, column: i32, parent: &QModelIndex) -> QModelIndex;
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut MessagesModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut MessagesModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut MessagesModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut MessagesModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut MessagesModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut MessagesModel>);
        #[inherit]
        #[qsignal]
        #[cxx_name = "dataChanged"]
        unsafe fn data_changed(
            self: Pin<&mut MessagesModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for MessagesModel {}
    impl cxx_qt::Initialize for MessagesModel {}

    extern "RustQt" {
        #[qobject]
        #[base = QAbstractListModel]
        #[qml_element]
        #[qml_singleton]
        type SecondMessagesModel = super::SecondMessagesModelRust;

        #[cxx_override]
        fn data(self: &SecondMessagesModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &SecondMessagesModel) -> QHash_i32_QByteArray;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &SecondMessagesModel, parent: &QModelIndex) -> i32;
        /// The identity (first role) of a row, for the screenshot hook.
        #[qinvokable]
        #[cxx_name = "idAt"]
        fn id_at(self: &SecondMessagesModel, row: i32) -> QString;
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn index(
            self: &SecondMessagesModel,
            row: i32,
            column: i32,
            parent: &QModelIndex,
        ) -> QModelIndex;
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut SecondMessagesModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut SecondMessagesModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut SecondMessagesModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut SecondMessagesModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut SecondMessagesModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut SecondMessagesModel>);
        #[inherit]
        #[qsignal]
        #[cxx_name = "dataChanged"]
        unsafe fn data_changed(
            self: Pin<&mut SecondMessagesModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for SecondMessagesModel {}
    impl cxx_qt::Initialize for SecondMessagesModel {}

    extern "RustQt" {
        #[qobject]
        #[base = QAbstractListModel]
        #[qml_element]
        #[qml_singleton]
        type TrafficModel = super::TrafficModelRust;

        #[cxx_override]
        fn data(self: &TrafficModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &TrafficModel) -> QHash_i32_QByteArray;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &TrafficModel, parent: &QModelIndex) -> i32;
        /// The identity (first role) of a row, for the screenshot hook.
        #[qinvokable]
        #[cxx_name = "idAt"]
        fn id_at(self: &TrafficModel, row: i32) -> QString;
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn index(self: &TrafficModel, row: i32, column: i32, parent: &QModelIndex) -> QModelIndex;
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut TrafficModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut TrafficModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut TrafficModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut TrafficModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut TrafficModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut TrafficModel>);
        #[inherit]
        #[qsignal]
        #[cxx_name = "dataChanged"]
        unsafe fn data_changed(
            self: Pin<&mut TrafficModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for TrafficModel {}
    impl cxx_qt::Initialize for TrafficModel {}

    extern "RustQt" {
        #[qobject]
        #[base = QAbstractListModel]
        #[qml_element]
        #[qml_singleton]
        type DataSheetModel = super::DataSheetModelRust;

        #[cxx_override]
        fn data(self: &DataSheetModel, index: &QModelIndex, role: i32) -> QVariant;
        #[cxx_override]
        #[cxx_name = "roleNames"]
        fn role_names(self: &DataSheetModel) -> QHash_i32_QByteArray;
        #[cxx_override]
        #[cxx_name = "rowCount"]
        fn row_count(self: &DataSheetModel, parent: &QModelIndex) -> i32;
        /// The identity (first role) of a row, for the screenshot hook.
        #[qinvokable]
        #[cxx_name = "idAt"]
        fn id_at(self: &DataSheetModel, row: i32) -> QString;
    }

    unsafe extern "RustQt" {
        #[inherit]
        fn index(self: &DataSheetModel, row: i32, column: i32, parent: &QModelIndex)
        -> QModelIndex;
        #[inherit]
        #[cxx_name = "beginInsertRows"]
        unsafe fn begin_insert_rows(
            self: Pin<&mut DataSheetModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endInsertRows"]
        unsafe fn end_insert_rows(self: Pin<&mut DataSheetModel>);
        #[inherit]
        #[cxx_name = "beginRemoveRows"]
        unsafe fn begin_remove_rows(
            self: Pin<&mut DataSheetModel>,
            parent: &QModelIndex,
            first: i32,
            last: i32,
        );
        #[inherit]
        #[cxx_name = "endRemoveRows"]
        unsafe fn end_remove_rows(self: Pin<&mut DataSheetModel>);
        #[inherit]
        #[cxx_name = "beginResetModel"]
        unsafe fn begin_reset_model(self: Pin<&mut DataSheetModel>);
        #[inherit]
        #[cxx_name = "endResetModel"]
        unsafe fn end_reset_model(self: Pin<&mut DataSheetModel>);
        #[inherit]
        #[qsignal]
        #[cxx_name = "dataChanged"]
        unsafe fn data_changed(
            self: Pin<&mut DataSheetModel>,
            top_left: &QModelIndex,
            bottom_right: &QModelIndex,
            roles: &QList_i32,
        );
    }

    impl cxx_qt::Threading for DataSheetModel {}
    impl cxx_qt::Initialize for DataSheetModel {}
}

use core::pin::Pin;

use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{
    QByteArray, QHash, QHashPair_i32_QByteArray, QList, QModelIndex, QString, QVariant,
};

use crate::core::rows::{
    AccountRow, AreaRow, Cell, ConvRow, MsgRow, Op, Row, RowStore, SheetRow, TrafficRow,
};

/// The role number of the first role; Qt's `UserRole`.
pub(super) const FIRST_ROLE: i32 = 256;

pub(super) fn variant(cell: Cell) -> QVariant {
    match cell {
        Cell::Str(s) => QVariant::from(&QString::from(s.as_str())),
        Cell::Int(i) => QVariant::from(&i),
        Cell::Bool(b) => QVariant::from(&b),
    }
}

pub(super) fn role_hash<R: Row>() -> QHash<QHashPair_i32_QByteArray> {
    let mut hash = QHash::<QHashPair_i32_QByteArray>::default();
    for (i, name) in R::ROLES.iter().enumerate() {
        hash.insert(
            FIRST_ROLE + i32::try_from(i).unwrap_or(0),
            QByteArray::from(*name),
        );
    }
    hash
}

pub(super) fn row_data<R: Row>(store: &RowStore<R>, row: i32, role: i32) -> QVariant {
    let (Ok(row), Ok(role)) = (usize::try_from(row), usize::try_from(role - FIRST_ROLE)) else {
        return QVariant::default();
    };
    match store.rows.get(row) {
        Some(r) if role < R::ROLES.len() => variant(r.cell(role)),
        _ => QVariant::default(),
    }
}

pub(super) fn row_id<R: Row>(store: &RowStore<R>, row: i32) -> QString {
    let id = usize::try_from(row)
        .ok()
        .and_then(|r| store.rows.get(r))
        .map_or_else(String::new, Row::id);
    QString::from(id.as_str())
}

pub(super) fn at(i: usize) -> i32 {
    i32::try_from(i).unwrap_or(i32::MAX)
}

macro_rules! list_model {
    ($ty:ident, $rust:ident, $row:ty, $fetch:ident) => {
        #[derive(Default)]
        pub struct $rust {
            store: RowStore<$row>,
        }

        impl cxx_qt::Initialize for qobject::$ty {
            fn initialize(self: Pin<&mut Self>) {
                super::register_refresher(self.qt_thread(), Self::refresh);
                self.refresh();
            }
        }

        impl qobject::$ty {
            pub fn row_count(&self, _parent: &QModelIndex) -> i32 {
                at(self.rust().store.rows.len())
            }

            pub fn data(&self, index: &QModelIndex, role: i32) -> QVariant {
                row_data(&self.rust().store, index.row(), role)
            }

            pub fn role_names(&self) -> QHash<QHashPair_i32_QByteArray> {
                role_hash::<$row>()
            }

            pub fn id_at(&self, row: i32) -> QString {
                row_id(&self.rust().store, row)
            }

            /// Takes the core's rows over, as row operations.
            fn refresh(mut self: Pin<&mut Self>) {
                let Some(core) = super::core() else { return };
                let new = core.$fetch();
                crate::core::perfmark::rows(stringify!($ty), new.len());
                let ops = self.rust().store.plan(&new);
                let none = QModelIndex::default();
                for op in &ops {
                    // Qt wants to know before and after the data changes.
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
    };
}
list_model!(AccountsModel, AccountsModelRust, AccountRow, accounts_rows);
list_model!(AreasModel, AreasModelRust, AreaRow, areas_rows);
list_model!(
    ConversationsModel,
    ConversationsModelRust,
    ConvRow,
    conversation_rows
);
list_model!(MessagesModel, MessagesModelRust, MsgRow, message_rows);
list_model!(
    SecondMessagesModel,
    SecondMessagesModelRust,
    MsgRow,
    second_message_rows
);
list_model!(TrafficModel, TrafficModelRust, TrafficRow, traffic_rows);
list_model!(DataSheetModel, DataSheetModelRust, SheetRow, sheet_rows);
