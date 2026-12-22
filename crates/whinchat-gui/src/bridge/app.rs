//! The QObject `App`, registered as a QML singleton in `eu.whinchat.app`.
//!
//! It owns no state of its own. Properties mirror the core's [`Snapshot`];
//! invokables forward to [`Core::dispatch`]. The core calls `notify_change`
//! from any thread; the refresh then runs on the Qt thread. The lists live in
//! the models of `models.rs`.

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    unsafe extern "C++" {
        include!("webview_init.h");
        /// Prepares Qt WebEngine; call before the application object exists.
        fn init_webview();
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(bool, signed_in, cxx_name = "signedIn")]
        #[qproperty(QString, connection)]
        #[qproperty(bool, busy)]
        #[qproperty(QString, error_text, cxx_name = "errorText")]
        #[qproperty(QString, error_info, cxx_name = "errorInfo")]
        #[qproperty(bool, first_start_done, cxx_name = "firstStartDone")]
        #[qproperty(QString, language)]
        #[qproperty(QString, theme)]
        #[qproperty(QString, accent)]
        #[qproperty(i32, revision)]
        #[qproperty(QString, sign_in_state, cxx_name = "signInState")]
        #[qproperty(QString, sign_in_url, cxx_name = "signInUrl")]
        #[qproperty(QString, sign_in_code, cxx_name = "signInCode")]
        #[qproperty(QString, sign_in_backend, cxx_name = "signInBackend")]
        #[qproperty(QString, sign_in_step, cxx_name = "signInStep")]
        #[qproperty(QString, sign_in_info, cxx_name = "signInInfo")]
        #[qproperty(QString, verify_json, cxx_name = "verifyJson")]
        #[qproperty(QString, members_json, cxx_name = "membersJson")]
        #[qproperty(QString, key_backup_json, cxx_name = "keyBackupJson")]
        #[qproperty(QString, spaces_json, cxx_name = "spacesJson")]
        #[qproperty(QString, sso_json, cxx_name = "ssoJson")]
        #[qproperty(QString, last_added_account, cxx_name = "lastAddedAccount")]
        #[qproperty(QString, backends_json, cxx_name = "backendsJson")]
        #[qproperty(QString, current_area, cxx_name = "currentArea")]
        #[qproperty(i32, all_unread, cxx_name = "allUnread")]
        #[qproperty(QString, current_key, cxx_name = "currentKey")]
        #[qproperty(QString, current_account_id, cxx_name = "currentAccountId")]
        #[qproperty(QString, current_conv_id, cxx_name = "currentConvId")]
        #[qproperty(QString, current_title, cxx_name = "currentTitle")]
        #[qproperty(QString, current_account_name, cxx_name = "currentAccountName")]
        #[qproperty(QString, current_account_color, cxx_name = "currentAccountColor")]
        #[qproperty(QString, current_account_abbr, cxx_name = "currentAccountAbbr")]
        #[qproperty(QString, current_account_state, cxx_name = "currentAccountState")]
        #[qproperty(QString, current_level, cxx_name = "currentLevel")]
        #[qproperty(bool, current_cap_calendar, cxx_name = "currentCapCalendar")]
        #[qproperty(bool, current_cap_calls, cxx_name = "currentCapCalls")]
        #[qproperty(bool, current_cap_reactions, cxx_name = "currentCapReactions")]
        #[qproperty(bool, current_cap_attachments, cxx_name = "currentCapAttachments")]
        #[qproperty(bool, current_cap_read_receipts, cxx_name = "currentCapReadReceipts")]
        #[qproperty(
            bool,
            current_cap_typing_indicator,
            cxx_name = "currentCapTypingIndicator"
        )]
        #[qproperty(bool, current_cap_presence, cxx_name = "currentCapPresence")]
        #[qproperty(bool, current_cap_link_previews, cxx_name = "currentCapLinkPreviews")]
        #[qproperty(QString, presence)]
        #[qproperty(bool, require_quantum_safe, cxx_name = "requireQuantumSafe")]
        #[qproperty(bool, load_external_on_click, cxx_name = "loadExternalOnClick")]
        #[qproperty(bool, notification_hide_content, cxx_name = "notificationHideContent")]
        #[qproperty(bool, calls_hide_ip, cxx_name = "callsHideIp")]
        #[qproperty(QString, data_sheet_account, cxx_name = "dataSheetAccount")]
        #[qproperty(QString, backup_json, cxx_name = "backupJson")]
        #[qproperty(QString, placeholders_json, cxx_name = "placeholdersJson")]
        #[qproperty(bool, check_updates, cxx_name = "checkUpdates")]
        #[qproperty(bool, plugins_enabled, cxx_name = "pluginsEnabled")]
        #[qproperty(QString, plugins_json, cxx_name = "pluginsJson")]
        #[qproperty(QString, policy_json, cxx_name = "policyJson")]
        #[qproperty(QString, support_json, cxx_name = "supportJson")]
        #[qproperty(QString, net_json, cxx_name = "netJson")]
        #[qproperty(QString, update_version, cxx_name = "updateVersion")]
        #[qproperty(QString, update_url, cxx_name = "updateUrl")]
        #[qproperty(i32, font_scale, cxx_name = "fontScale")]
        #[qproperty(bool, compact)]
        #[qproperty(bool, show_abbr, cxx_name = "showAbbr")]
        #[qproperty(bool, format_bar, cxx_name = "formatBar")]
        #[qproperty(bool, split)]
        #[qproperty(i32, split_ratio, cxx_name = "splitRatio")]
        #[qproperty(QString, send_mode, cxx_name = "sendMode")]
        #[qproperty(QString, reduced_motion, cxx_name = "reducedMotion")]
        #[qproperty(bool, motion_reduced, cxx_name = "motionReduced")]
        #[qproperty(QString, second)]
        #[qproperty(i32, focused_pane, cxx_name = "focusedPane")]
        #[qproperty(QString, search_json, cxx_name = "searchJson")]
        #[qproperty(bool, conversations_more, cxx_name = "conversationsMore")]
        #[qproperty(QString, conv_search_json, cxx_name = "convSearchJson")]
        #[qproperty(QString, cache_json, cxx_name = "cacheJson")]
        #[qproperty(QString, jump_message, cxx_name = "jumpMessage")]
        #[qproperty(QString, current_process_state, cxx_name = "currentProcessState")]
        #[qproperty(QString, current_process_text, cxx_name = "currentProcessText")]
        #[qproperty(bool, current_has_older, cxx_name = "currentHasOlder")]
        #[qproperty(bool, current_loading_older, cxx_name = "currentLoadingOlder")]
        #[qproperty(QString, screenshot_spec, cxx_name = "screenshotSpec")]
        type App = super::AppRust;
        #[qinvokable]
        fn init(self: Pin<&mut App>);
        #[qinvokable]
        fn tr(self: &App, key: &QString, revision: i32) -> QString;
        #[qinvokable]
        #[cxx_name = "themeJson"]
        fn theme_json(self: &App, id: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "versionText"]
        fn version_text(self: &App) -> QString;
        #[qinvokable]
        #[cxx_name = "whatsNew"]
        fn whats_new(self: &App) -> QString;
        #[qinvokable]
        fn manual(self: &App, query: &QString, mark_bg: &QString, mark_fg: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "trArgs"]
        fn tr_args(self: &App, key: &QString, args_json: &QString, revision: i32) -> QString;
        #[qinvokable]
        #[cxx_name = "beginSignIn"]
        fn begin_sign_in(
            self: &App,
            backend: &QString,
            kind: &QString,
            browser: bool,
            server: &QString,
        );
        #[qinvokable]
        #[cxx_name = "beginPasswordSignIn"]
        fn begin_password_sign_in(
            self: &App,
            backend: &QString,
            server: &QString,
            user: &QString,
            password: &QString,
        );
        #[qinvokable]
        #[cxx_name = "discoverSso"]
        fn discover_sso(self: &App, backend: &QString, server: &QString);
        #[qinvokable]
        #[cxx_name = "beginSsoSignIn"]
        fn begin_sso_sign_in(self: &App, backend: &QString, server: &QString, provider: &QString);
        #[qinvokable]
        #[cxx_name = "selectSpace"]
        fn select_space(self: &App, account_id: &QString, space_id: &QString);
        #[qinvokable]
        #[cxx_name = "loadSpaceRooms"]
        fn load_space_rooms(self: &App, account_id: &QString, space_id: &QString);
        #[qinvokable]
        #[cxx_name = "closeSpaceRooms"]
        fn close_space_rooms(self: &App);
        #[qinvokable]
        #[cxx_name = "joinSpaceRoom"]
        fn join_space_room(self: &App, account_id: &QString, room_id: &QString);
        #[qinvokable]
        #[cxx_name = "beginStepwiseSignIn"]
        fn begin_stepwise_sign_in(self: &App, backend: &QString);
        #[qinvokable]
        #[cxx_name = "continueSignIn"]
        fn continue_sign_in(self: &App, input: &QString);
        #[qinvokable]
        #[cxx_name = "startVerification"]
        fn start_verification(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "acceptVerification"]
        fn accept_verification(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "confirmVerification"]
        fn confirm_verification(self: &App, account_id: &QString, matches: bool);
        #[qinvokable]
        #[cxx_name = "cancelVerification"]
        fn cancel_verification(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "closeVerification"]
        fn close_verification(self: &App);
        #[qinvokable]
        #[cxx_name = "startPersonVerification"]
        fn start_person_verification(self: &App, account_id: &QString, person_id: &QString);
        #[qinvokable]
        #[cxx_name = "loadMembers"]
        fn load_members(self: &App, account_id: &QString, conv_id: &QString);
        #[qinvokable]
        #[cxx_name = "closeMembers"]
        fn close_members(self: &App);
        #[qinvokable]
        #[cxx_name = "refreshKeyBackup"]
        fn refresh_key_backup(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "enableKeyBackup"]
        fn enable_key_backup(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "restoreKeyBackup"]
        fn restore_key_backup(self: &App, account_id: &QString, recovery_key: &QString);
        #[qinvokable]
        #[cxx_name = "closeKeyBackup"]
        fn close_key_backup(self: &App);
        #[qinvokable]
        #[cxx_name = "takeRecoveryKey"]
        fn take_recovery_key(self: &App, account_id: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "completeSignIn"]
        fn complete_sign_in(self: &App, address: &QString);
        #[qinvokable]
        #[cxx_name = "cancelSignIn"]
        fn cancel_sign_in(self: &App);
        #[qinvokable]
        #[cxx_name = "signOut"]
        fn sign_out(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "renameAccount"]
        fn rename_account(self: &App, account_id: &QString, label: &QString);
        #[qinvokable]
        #[cxx_name = "setAccountColor"]
        fn set_account_color(self: &App, account_id: &QString, color: &QString);
        #[qinvokable]
        #[cxx_name = "setAccountAbbr"]
        fn set_account_abbr(self: &App, account_id: &QString, abbr: &QString);
        #[qinvokable]
        #[cxx_name = "setAccountArea"]
        fn set_account_area(self: &App, account_id: &QString, area_id: &QString);
        #[qinvokable]
        #[cxx_name = "setAllowUnprotected"]
        fn set_allow_unprotected(self: &App, account_id: &QString, allowed: bool);
        #[qinvokable]
        #[cxx_name = "setReadReceipts"]
        fn set_read_receipts(self: &App, account_id: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setCallsPrivatePeers"]
        fn set_calls_private_peers(self: &App, account_id: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setTypingIndicator"]
        fn set_typing_indicator(self: &App, account_id: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setPresence"]
        fn set_presence_to(self: &App, account_id: &QString, name: &QString);
        #[qinvokable]
        #[cxx_name = "createArea"]
        fn create_area(self: &App, name: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "renameArea"]
        fn rename_area(self: &App, area_id: &QString, name: &QString);
        #[qinvokable]
        #[cxx_name = "deleteArea"]
        fn delete_area(self: &App, area_id: &QString);
        #[qinvokable]
        #[cxx_name = "selectArea"]
        fn select_area(self: &App, area_id: &QString);
        #[qinvokable]
        #[cxx_name = "selectConversation"]
        fn select_conversation(self: &App, account_id: &QString, conv_id: &QString);
        #[qinvokable]
        #[cxx_name = "sendMessage"]
        fn send_message(self: &App, account_id: &QString, conv_id: &QString, text: &QString);
        #[qinvokable]
        #[cxx_name = "unlockExternal"]
        fn unlock_external(
            self: &App,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
        );
        #[qinvokable]
        #[cxx_name = "externalContentAllowed"]
        fn external_content_allowed(
            self: &App,
            account_id: &QString,
            conv_id: &QString,
            message_id: &QString,
        ) -> bool;
        #[qinvokable]
        #[cxx_name = "securityDetails"]
        fn security_details(self: &App, account_id: &QString, conv_id: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "setRequireQuantumSafe"]
        fn set_require_quantum_safe_to(self: &App, on: bool);
        #[qinvokable]
        #[cxx_name = "setLoadExternalOnClick"]
        fn set_load_external_on_click_to(self: &App, on: bool);
        #[qinvokable]
        #[cxx_name = "setNotificationHideContent"]
        fn set_notification_hide_content_to(self: &App, on: bool);
        #[qinvokable]
        #[cxx_name = "setCallsHideIp"]
        fn set_calls_hide_ip_to(self: &App, on: bool);
        #[qinvokable]
        #[cxx_name = "loadDataSheet"]
        fn load_data_sheet(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "setFeatureEnabled"]
        fn set_feature_enabled(self: &App, account_id: &QString, feature: &QString, enabled: bool);
        #[qinvokable]
        #[cxx_name = "clearTrafficLog"]
        fn clear_traffic_log(self: &App);
        #[qinvokable]
        #[cxx_name = "deleteAllLocalData"]
        fn delete_all_local_data(self: &App);
        #[qinvokable]
        #[cxx_name = "setLanguage"]
        fn set_language_to(self: &App, code: &QString);
        #[qinvokable]
        #[cxx_name = "setTheme"]
        fn set_theme_to(self: &App, name: &QString);
        #[qinvokable]
        #[cxx_name = "setAccent"]
        fn set_accent_to(self: &App, color: &QString);
        #[qinvokable]
        #[cxx_name = "setUi"]
        fn set_ui(self: &App, key: &QString, value: &QString);
        #[qinvokable]
        #[cxx_name = "selectSecond"]
        fn select_second(self: &App, account_id: &QString, conv_id: &QString);
        #[qinvokable]
        #[cxx_name = "focusPane"]
        fn focus_pane(self: &App, pane: i32);
        #[qinvokable]
        #[cxx_name = "clearError"]
        fn clear_error(self: &App);
        #[qinvokable]
        #[cxx_name = "setSyncOut"]
        fn set_sync_out(self: &App, account_id: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "setSyncIn"]
        fn set_sync_in(self: &App, account_id: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "exportSettings"]
        fn export_settings(self: &App, path: &QString);
        #[qinvokable]
        #[cxx_name = "exportSettingsEncrypted"]
        fn export_settings_encrypted(self: &App, path: &QString, passphrase: &QString);
        #[qinvokable]
        #[cxx_name = "importPassphrase"]
        fn import_passphrase(self: &App, passphrase: &QString, cost_agreed: bool);
        #[qinvokable]
        #[cxx_name = "setImportSection"]
        fn set_import_section(self: &App, name: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "passphraseStrength"]
        fn passphrase_strength(self: &App, text: &QString) -> i32;
        #[qinvokable]
        #[cxx_name = "previewImport"]
        fn preview_import(self: &App, path: &QString);
        #[qinvokable]
        #[cxx_name = "applyImport"]
        fn apply_import(self: &App);
        #[qinvokable]
        #[cxx_name = "cancelImport"]
        fn cancel_import(self: &App);
        #[qinvokable]
        #[cxx_name = "undoImport"]
        fn undo_import(self: &App);
        #[qinvokable]
        #[cxx_name = "signInAs"]
        fn sign_in_as(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "removePlaceholder"]
        fn remove_placeholder(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "setCheckUpdates"]
        fn set_check_updates_to(self: &App, on: bool);
        #[qinvokable]
        #[cxx_name = "dismissUpdate"]
        fn dismiss_update(self: &App);
        #[qinvokable]
        #[cxx_name = "setPluginsEnabled"]
        fn set_plugins_enabled_to(self: &App, on: bool);
        #[qinvokable]
        #[cxx_name = "setPluginEnabled"]
        fn set_plugin_enabled_to(self: &App, name: &QString, on: bool);
        #[qinvokable]
        #[cxx_name = "grantPlugin"]
        fn grant_plugin(self: &App, name: &QString, permission: &QString, hosts: &QString);
        #[qinvokable]
        #[cxx_name = "revokePlugin"]
        fn revoke_plugin(self: &App, name: &QString, permission: &QString);
        #[qinvokable]
        #[cxx_name = "testPlugin"]
        fn test_plugin(self: &App, name: &QString);
        #[qinvokable]
        #[cxx_name = "retryPlugin"]
        fn retry_plugin(self: &App, name: &QString);
        #[qinvokable]
        #[cxx_name = "rescanPlugins"]
        fn rescan_plugins(self: &App);
        #[qinvokable]
        #[cxx_name = "setProxy"]
        fn set_proxy(
            self: &App,
            mode: &QString,
            url: &QString,
            user: &QString,
            password: &QString,
            no_proxy: &QString,
        );
        #[qinvokable]
        #[cxx_name = "addCaFile"]
        fn add_ca_file(self: &App, path: &QString);
        #[qinvokable]
        #[cxx_name = "removeCa"]
        fn remove_ca(self: &App, fingerprint: &QString);
        #[qinvokable]
        #[cxx_name = "writeSupportBundle"]
        fn write_support_bundle(self: &App, folder: &QString, include_hosts: bool);
        #[qinvokable]
        #[cxx_name = "setCacheRetention"]
        fn set_cache_retention(self: &App, account_id: &QString, retention: &QString);
        #[qinvokable]
        #[cxx_name = "clearCache"]
        fn clear_cache(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "clearAllCaches"]
        fn clear_all_caches(self: &App);
        #[qinvokable]
        #[cxx_name = "rotateLocalKeys"]
        fn rotate_local_keys(self: &App);
        #[qinvokable]
        #[cxx_name = "refreshCache"]
        fn refresh_cache(self: &App);
        #[qinvokable]
        fn search(self: &App, query: &QString, filters_json: &QString);
        #[qinvokable]
        #[cxx_name = "clearSearch"]
        fn clear_search(self: &App);
        #[qinvokable]
        #[cxx_name = "loadMoreConversations"]
        fn load_more_conversations(self: &App);
        #[qinvokable]
        #[cxx_name = "searchConversationsOnServer"]
        fn search_conversations_on_server(self: &App, query: &QString);
        #[qinvokable]
        #[cxx_name = "searchWho"]
        fn search_who(self: &App, query: &QString, accounts_json: &QString) -> QString;
        #[qinvokable]
        #[cxx_name = "openMessage"]
        fn open_message(self: &App, account_id: &QString, conv_id: &QString, message_id: &QString);
        #[qinvokable]
        #[cxx_name = "clearJump"]
        fn clear_jump(self: &App);
        #[qinvokable]
        #[cxx_name = "restartProcess"]
        fn restart_process(self: &App, account_id: &QString);
        #[qinvokable]
        #[cxx_name = "loadOlder"]
        fn load_older(self: &App, account_id: &QString, conv_id: &QString);
    }

    impl cxx_qt::Threading for App {}
}

use core::pin::Pin;
use std::sync::OnceLock;

use cxx_qt::Threading;
use cxx_qt_lib::QString;
use whinchat_protocol::AccountKind;

use crate::core::{Command, KeyCommand, Snapshot, SpaceCommand, SsoCommand};

/// JSON of the `--screenshot` test hook (empty in normal runs).
static SCREENSHOT: OnceLock<String> = OnceLock::new();

/// Prepares the embedded web view used by the sign-in window.
pub fn init_web_view() {
    qobject::init_webview();
}

/// Hands the test hook's settings to QML; call before the engine loads.
pub fn install_screenshot(spec_json: String) {
    let _ = SCREENSHOT.set(spec_json);
}

#[derive(Default)]
pub struct AppRust {
    signed_in: bool,
    connection: QString,
    busy: bool,
    error_text: QString,
    error_info: QString,
    first_start_done: bool,
    language: QString,
    theme: QString,
    accent: QString,
    revision: i32,
    sign_in_state: QString,
    sign_in_url: QString,
    sign_in_code: QString,
    sign_in_backend: QString,
    sign_in_step: QString,
    sign_in_info: QString,
    verify_json: QString,
    members_json: QString,
    key_backup_json: QString,
    spaces_json: QString,
    sso_json: QString,
    last_added_account: QString,
    backends_json: QString,
    current_area: QString,
    all_unread: i32,
    current_key: QString,
    current_account_id: QString,
    current_conv_id: QString,
    current_title: QString,
    current_account_name: QString,
    current_account_color: QString,
    current_account_abbr: QString,
    current_account_state: QString,
    current_level: QString,
    current_cap_calendar: bool,
    current_cap_calls: bool,
    current_cap_reactions: bool,
    current_cap_attachments: bool,
    current_cap_read_receipts: bool,
    current_cap_typing_indicator: bool,
    current_cap_presence: bool,
    current_cap_link_previews: bool,
    presence: QString,
    require_quantum_safe: bool,
    load_external_on_click: bool,
    notification_hide_content: bool,
    calls_hide_ip: bool,
    data_sheet_account: QString,
    backup_json: QString,
    placeholders_json: QString,
    check_updates: bool,
    plugins_enabled: bool,
    plugins_json: QString,
    policy_json: QString,
    support_json: QString,
    net_json: QString,
    update_version: QString,
    update_url: QString,
    screenshot_spec: QString,
    font_scale: i32,
    compact: bool,
    show_abbr: bool,
    format_bar: bool,
    split: bool,
    split_ratio: i32,
    send_mode: QString,
    reduced_motion: QString,
    motion_reduced: bool,
    second: QString,
    focused_pane: i32,
    search_json: QString,
    conversations_more: bool,
    conv_search_json: QString,
    cache_json: QString,
    jump_message: QString,
    current_process_state: QString,
    current_process_text: QString,
    current_has_older: bool,
    current_loading_older: bool,
}

fn send(command: Command) {
    if let Some(c) = super::core() {
        c.dispatch(command);
    }
}

fn kind_of(kind: &QString) -> AccountKind {
    if kind.to_string() == "work" {
        AccountKind::Work
    } else {
        AccountKind::Personal
    }
}

fn q(v: &str) -> QString {
    QString::from(v)
}

impl qobject::App {
    pub fn init(mut self: Pin<&mut Self>) {
        super::register_refresher(self.qt_thread(), Self::refresh);
        let spec = SCREENSHOT.get().map_or("", String::as_str);
        self.as_mut().set_screenshot_spec(q(spec));
        self.refresh();
    }

    /// Copies the core's snapshot into the properties.
    fn refresh(mut self: Pin<&mut Self>) {
        let Some(core) = super::core() else { return };
        let s: Snapshot = core.snapshot();
        self.as_mut().set_signed_in(s.signed_in);
        self.as_mut().set_connection(q(&s.connection));
        self.as_mut().set_busy(s.busy);
        self.as_mut().set_error_text(q(&s.error_text));
        self.as_mut().set_error_info(q(&s.error_info));
        self.as_mut().set_first_start_done(s.first_start_done);
        self.as_mut().set_language(q(&s.language));
        self.as_mut().set_theme(q(&s.theme));
        self.as_mut().set_accent(q(&s.accent));
        self.as_mut().set_revision(s.revision);
        self.as_mut().set_sign_in_state(q(&s.sign_in_state));
        self.as_mut().set_sign_in_url(q(&s.sign_in_url));
        self.as_mut().set_sign_in_code(q(&s.sign_in_code));
        self.as_mut().set_sign_in_backend(q(&s.sign_in_backend));
        self.as_mut().set_sign_in_step(q(&s.sign_in_step));
        self.as_mut().set_sign_in_info(q(&s.sign_in_info));
        self.as_mut().set_verify_json(q(&s.verify_json));
        self.as_mut().set_members_json(q(&s.members_json));
        self.as_mut().set_key_backup_json(q(&s.key_backup_json));
        self.as_mut().set_spaces_json(q(&s.spaces_json));
        self.as_mut().set_sso_json(q(&s.sso_json));
        self.as_mut()
            .set_last_added_account(q(&s.last_added_account));
        self.as_mut().set_backends_json(q(&s.backends_json));
        self.as_mut().set_current_area(q(&s.current_area));
        self.as_mut()
            .set_all_unread(i32::try_from(s.all_unread).unwrap_or(i32::MAX));
        self.as_mut().set_current_key(q(&s.current_key));
        self.as_mut()
            .set_current_account_id(q(&s.current_account_id));
        self.as_mut().set_current_conv_id(q(&s.current_conv_id));
        self.as_mut().set_current_title(q(&s.current_title));
        self.as_mut()
            .set_current_account_name(q(&s.current_account_name));
        self.as_mut()
            .set_current_account_color(q(&s.current_account_color));
        self.as_mut()
            .set_current_account_abbr(q(&s.current_account_abbr));
        self.as_mut()
            .set_current_account_state(q(&s.current_account_state));
        self.as_mut().set_current_level(q(&s.current_level));
        let c = s.current_caps;
        self.as_mut().set_current_cap_calendar(c[0]);
        self.as_mut().set_current_cap_calls(c[1]);
        self.as_mut().set_current_cap_reactions(c[2]);
        self.as_mut().set_current_cap_attachments(c[3]);
        self.as_mut().set_current_cap_read_receipts(c[4]);
        self.as_mut().set_current_cap_typing_indicator(c[5]);
        self.as_mut().set_current_cap_presence(c[6]);
        self.as_mut().set_current_cap_link_previews(c[7]);
        self.as_mut().set_presence(q(&s.presence));
        self.as_mut()
            .set_require_quantum_safe(s.require_quantum_safe);
        self.as_mut()
            .set_load_external_on_click(s.load_external_on_click);
        self.as_mut()
            .set_notification_hide_content(s.notification_hide_content);
        self.as_mut().set_calls_hide_ip(s.calls_hide_ip);
        self.as_mut()
            .set_data_sheet_account(q(&s.data_sheet_account));
        self.as_mut().set_backup_json(q(&s.backup_json));
        self.as_mut().set_placeholders_json(q(&s.placeholders_json));
        self.as_mut().set_check_updates(s.check_updates);
        self.as_mut().set_plugins_enabled(s.plugins_enabled);
        self.as_mut().set_plugins_json(q(&s.plugins_json));
        self.as_mut().set_policy_json(q(&s.policy_json));
        self.as_mut().set_support_json(q(&s.support_json));
        self.as_mut().set_net_json(q(&s.net_json));
        self.as_mut().set_update_version(q(&s.update_version));
        self.as_mut().set_update_url(q(&s.update_url));
        self.as_mut().set_font_scale(s.font_scale);
        self.as_mut().set_compact(s.compact);
        self.as_mut().set_show_abbr(s.show_abbr);
        self.as_mut().set_format_bar(s.format_bar);
        self.as_mut().set_split(s.split);
        self.as_mut().set_split_ratio(s.split_ratio);
        self.as_mut().set_send_mode(q(&s.send_mode));
        self.as_mut().set_reduced_motion(q(&s.reduced_motion));
        self.as_mut().set_motion_reduced(s.motion_reduced);
        self.as_mut().set_second(q(&s.second));
        self.as_mut().set_focused_pane(s.focused_pane);
        self.as_mut().set_search_json(q(&s.search_json));
        self.as_mut().set_conversations_more(s.conversations_more);
        self.as_mut().set_conv_search_json(q(&s.conv_search_json));
        self.as_mut().set_cache_json(q(&s.cache_json));
        self.as_mut().set_jump_message(q(&s.jump_message));
        self.as_mut()
            .set_current_process_state(q(&s.current_process_state));
        self.as_mut()
            .set_current_process_text(q(&s.current_process_text));
        self.as_mut().set_current_has_older(s.current_has_older);
        self.as_mut()
            .set_current_loading_older(s.current_loading_older);
    }

    pub fn tr(&self, key: &QString, _revision: i32) -> QString {
        let text = super::core().map_or_else(|| key.to_string(), |c| c.tr(&key.to_string(), None));
        q(&text)
    }

    /// The version and build of this program, as `--version` prints them.
    pub fn version_text(&self) -> QString {
        q(&format!(
            "{} ({})",
            env!("CARGO_PKG_VERSION"),
            env!("WHINCHAT_BUILD_ID")
        ))
    }

    /// The built-in "What's new" list of the help dialog, as a JSON array of texts.
    pub fn whats_new(&self) -> QString {
        q(&crate::core::whatsnew::json(&self.language().to_string()))
    }

    /// The built-in user manual in the language of the program, as JSON sections with the hits
    /// of `query` marked in `mark_bg` on `mark_fg` (docs/manual.md).
    pub fn manual(&self, query: &QString, mark_bg: &QString, mark_fg: &QString) -> QString {
        q(&crate::core::manual::json(
            &self.language().to_string(),
            &query.to_string(),
            &mark_bg.to_string(),
            &mark_fg.to_string(),
        ))
    }

    /// The JSON text of a built-in theme; empty for an unknown name.
    pub fn theme_json(&self, id: &QString) -> QString {
        q(crate::core::builtin_theme(&id.to_string()).unwrap_or(""))
    }

    pub fn tr_args(&self, key: &QString, args_json: &QString, _revision: i32) -> QString {
        let args = args_json.to_string();
        let text = super::core().map_or_else(
            || key.to_string(),
            |c| c.tr(&key.to_string(), Some(args.as_str())),
        );
        q(&text)
    }

    pub fn begin_sign_in(
        &self,
        backend: &QString,
        kind: &QString,
        browser: bool,
        server: &QString,
    ) {
        send(Command::BeginSignIn {
            backend: backend.to_string(),
            kind: kind_of(kind),
            browser,
            server: server.to_string(),
        });
    }

    pub fn begin_password_sign_in(
        &self,
        backend: &QString,
        server: &QString,
        user: &QString,
        password: &QString,
    ) {
        send(Command::BeginPasswordSignIn {
            backend: backend.to_string(),
            server: server.to_string(),
            user: user.to_string(),
            password: crate::core::Password(password.to_string()),
        });
    }

    pub fn begin_stepwise_sign_in(&self, backend: &QString) {
        send(Command::BeginStepwiseSignIn {
            backend: backend.to_string(),
        });
    }

    /// The input of a stepwise sign-in (phone number, code, password): it
    /// travels as a `Password`, which prints as nothing.
    pub fn continue_sign_in(&self, input: &QString) {
        send(Command::ContinueSignIn(crate::core::Password(
            input.to_string(),
        )));
    }

    pub fn start_verification(&self, account_id: &QString) {
        send(Command::StartVerification(account_id.to_string()));
    }

    pub fn accept_verification(&self, account_id: &QString) {
        send(Command::AcceptVerification(account_id.to_string()));
    }

    pub fn confirm_verification(&self, account_id: &QString, matches: bool) {
        send(Command::ConfirmVerification(
            account_id.to_string(),
            matches,
        ));
    }

    pub fn cancel_verification(&self, account_id: &QString) {
        send(Command::CancelVerification(account_id.to_string()));
    }

    pub fn close_verification(&self) {
        send(Command::CloseVerification);
    }

    pub fn start_person_verification(&self, account_id: &QString, person_id: &QString) {
        send(Command::Keys(KeyCommand::StartPersonVerification {
            account: account_id.to_string(),
            person: person_id.to_string(),
        }));
    }

    pub fn load_members(&self, account_id: &QString, conv_id: &QString) {
        send(Command::Keys(KeyCommand::LoadMembers {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
        }));
    }

    pub fn close_members(&self) {
        send(Command::Keys(KeyCommand::CloseMembers));
    }

    pub fn refresh_key_backup(&self, account_id: &QString) {
        send(Command::Keys(KeyCommand::RefreshBackup(
            account_id.to_string(),
        )));
    }

    pub fn enable_key_backup(&self, account_id: &QString) {
        send(Command::Keys(KeyCommand::EnableBackup(
            account_id.to_string(),
        )));
    }

    /// The typed recovery key travels as a `Password`, which prints as nothing.
    pub fn restore_key_backup(&self, account_id: &QString, recovery_key: &QString) {
        send(Command::Keys(KeyCommand::RestoreBackup {
            account: account_id.to_string(),
            key: crate::core::Password(recovery_key.to_string()),
        }));
    }

    pub fn discover_sso(&self, backend: &QString, server: &QString) {
        send(Command::Sso(SsoCommand::Discover {
            backend: backend.to_string(),
            server: server.to_string(),
        }));
    }

    pub fn begin_sso_sign_in(&self, backend: &QString, server: &QString, provider: &QString) {
        send(Command::Sso(SsoCommand::Begin {
            backend: backend.to_string(),
            server: server.to_string(),
            provider: provider.to_string(),
        }));
    }

    pub fn select_space(&self, account_id: &QString, space_id: &QString) {
        send(Command::Spaces(SpaceCommand::Select {
            account: account_id.to_string(),
            space: space_id.to_string(),
        }));
    }

    pub fn load_space_rooms(&self, account_id: &QString, space_id: &QString) {
        send(Command::Spaces(SpaceCommand::LoadRooms {
            account: account_id.to_string(),
            space: space_id.to_string(),
        }));
    }

    pub fn close_space_rooms(&self) {
        send(Command::Spaces(SpaceCommand::CloseRooms));
    }

    pub fn join_space_room(&self, account_id: &QString, room_id: &QString) {
        send(Command::Spaces(SpaceCommand::Join {
            account: account_id.to_string(),
            room: room_id.to_string(),
        }));
    }

    pub fn close_key_backup(&self) {
        send(Command::Keys(KeyCommand::CloseBackup));
    }

    /// The recovery key of a backup that was just set up, once; `""` for none.
    pub fn take_recovery_key(&self, account_id: &QString) -> QString {
        q(&super::core().map_or_else(String::new, |c| {
            c.take_recovery_key(&account_id.to_string())
        }))
    }

    pub fn complete_sign_in(&self, address: &QString) {
        let a = address.to_string();
        send(Command::CompleteSignIn((!a.is_empty()).then_some(a)));
    }

    pub fn cancel_sign_in(&self) {
        send(Command::CancelSignIn);
    }

    pub fn sign_out(&self, account_id: &QString) {
        send(Command::SignOut(account_id.to_string()));
    }

    pub fn rename_account(&self, account_id: &QString, label: &QString) {
        send(Command::RenameAccount(
            account_id.to_string(),
            label.to_string(),
        ));
    }

    pub fn set_account_color(&self, account_id: &QString, color: &QString) {
        send(Command::SetAccountColor(
            account_id.to_string(),
            color.to_string(),
        ));
    }

    pub fn set_account_abbr(&self, account_id: &QString, abbr: &QString) {
        send(Command::SetAccountAbbr(
            account_id.to_string(),
            abbr.to_string(),
        ));
    }

    pub fn set_account_area(&self, account_id: &QString, area_id: &QString) {
        send(Command::SetAccountArea(
            account_id.to_string(),
            area_id.to_string(),
        ));
    }

    pub fn set_allow_unprotected(&self, account_id: &QString, allowed: bool) {
        send(Command::SetAllowUnprotected(
            account_id.to_string(),
            allowed,
        ));
    }

    pub fn set_read_receipts(&self, account_id: &QString, on: bool) {
        send(Command::SetReadReceipts(account_id.to_string(), on));
    }

    pub fn set_calls_private_peers(&self, account_id: &QString, on: bool) {
        send(Command::SetCallsPrivatePeers(account_id.to_string(), on));
    }

    pub fn set_typing_indicator(&self, account_id: &QString, on: bool) {
        send(Command::SetTypingIndicator(account_id.to_string(), on));
    }

    pub fn set_sync_out(&self, account_id: &QString, on: bool) {
        send(Command::SetSyncOut(account_id.to_string(), on));
    }

    pub fn set_sync_in(&self, account_id: &QString, on: bool) {
        send(Command::SetSyncIn(account_id.to_string(), on));
    }

    pub fn export_settings(&self, path: &QString) {
        send(Command::ExportSettings(path.to_string()));
    }

    pub fn export_settings_encrypted(&self, path: &QString, passphrase: &QString) {
        send(Command::ExportSettingsEncrypted {
            path: path.to_string(),
            passphrase: crate::core::Passphrase::new(passphrase.to_string()),
        });
    }

    pub fn import_passphrase(&self, passphrase: &QString, cost_agreed: bool) {
        send(Command::ImportPassphrase(
            crate::core::Passphrase::new(passphrase.to_string()),
            cost_agreed,
        ));
    }

    pub fn set_import_section(&self, name: &QString, on: bool) {
        send(Command::ImportSection {
            name: name.to_string(),
            on,
        });
    }

    /// 0 empty, 1 too short, 2 long enough, 3 long and mixed (see `agefile::strength`).
    pub fn passphrase_strength(&self, text: &QString) -> i32 {
        i32::from(crate::core::passphrase_strength(&text.to_string()))
    }

    pub fn preview_import(&self, path: &QString) {
        send(Command::PreviewImport(path.to_string()));
    }

    pub fn apply_import(&self) {
        send(Command::ApplyImport);
    }

    pub fn cancel_import(&self) {
        send(Command::CancelImport);
    }

    pub fn undo_import(&self) {
        send(Command::UndoImport);
    }

    pub fn sign_in_as(&self, account_id: &QString) {
        send(Command::SignInAs(account_id.to_string()));
    }

    pub fn remove_placeholder(&self, account_id: &QString) {
        send(Command::RemovePlaceholder(account_id.to_string()));
    }

    pub fn set_check_updates_to(&self, on: bool) {
        send(Command::SetCheckUpdates(on));
    }

    pub fn set_plugins_enabled_to(&self, on: bool) {
        send(Command::SetPluginsEnabled(on));
    }

    pub fn set_plugin_enabled_to(&self, name: &QString, on: bool) {
        send(Command::SetPluginEnabled {
            name: name.to_string(),
            on,
        });
    }

    pub fn grant_plugin(&self, name: &QString, permission: &QString, hosts: &QString) {
        send(Command::GrantPlugin {
            name: name.to_string(),
            permission: permission.to_string(),
            hosts: hosts.to_string(),
        });
    }

    pub fn revoke_plugin(&self, name: &QString, permission: &QString) {
        send(Command::RevokePlugin {
            name: name.to_string(),
            permission: permission.to_string(),
        });
    }

    pub fn test_plugin(&self, name: &QString) {
        send(Command::TestPlugin(name.to_string()));
    }

    pub fn retry_plugin(&self, name: &QString) {
        send(Command::RetryPlugin(name.to_string()));
    }

    pub fn rescan_plugins(&self) {
        send(Command::RescanPlugins);
    }

    pub fn set_proxy(
        &self,
        mode: &QString,
        url: &QString,
        user: &QString,
        password: &QString,
        no_proxy: &QString,
    ) {
        send(Command::SetProxy {
            mode: mode.to_string(),
            url: url.to_string(),
            user: user.to_string(),
            password: crate::core::Password(password.to_string()),
            no_proxy: no_proxy.to_string(),
        });
    }

    pub fn add_ca_file(&self, path: &QString) {
        send(Command::AddCaFile(path.to_string()));
    }

    pub fn remove_ca(&self, fingerprint: &QString) {
        send(Command::RemoveCa(fingerprint.to_string()));
    }

    pub fn write_support_bundle(&self, folder: &QString, include_hosts: bool) {
        send(Command::WriteSupportBundle {
            folder: folder.to_string(),
            include_hosts,
        });
    }

    pub fn dismiss_update(&self) {
        send(Command::DismissUpdate);
    }

    pub fn set_cache_retention(&self, account_id: &QString, retention: &QString) {
        send(Command::SetCacheRetention(
            account_id.to_string(),
            retention.to_string(),
        ));
    }

    pub fn clear_cache(&self, account_id: &QString) {
        send(Command::ClearCache(account_id.to_string()));
    }

    pub fn clear_all_caches(&self) {
        send(Command::ClearAllCaches);
    }

    pub fn rotate_local_keys(&self) {
        send(Command::RotateKeys);
    }

    pub fn refresh_cache(&self) {
        send(Command::RefreshCache);
    }

    pub fn search(&self, query: &QString, filters_json: &QString) {
        send(Command::Search {
            query: query.to_string(),
            filters: filters_json.to_string(),
        });
    }

    /// The people the search can filter by (JSON, see `docs/gui-contract.md`).
    pub fn search_who(&self, query: &QString, accounts_json: &QString) -> QString {
        super::core().map_or_else(
            || q("[]"),
            |c| q(&c.search_who(&query.to_string(), &accounts_json.to_string())),
        )
    }

    pub fn clear_search(&self) {
        send(Command::ClearSearch);
    }

    pub fn load_more_conversations(&self) {
        send(Command::LoadMoreConversations);
    }

    pub fn search_conversations_on_server(&self, query: &QString) {
        send(Command::SearchConversationsOnServer(query.to_string()));
    }

    pub fn open_message(&self, account_id: &QString, conv_id: &QString, message_id: &QString) {
        send(Command::OpenMessage {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
            message: message_id.to_string(),
        });
    }

    pub fn clear_jump(&self) {
        send(Command::ClearJump);
    }

    pub fn restart_process(&self, account_id: &QString) {
        send(Command::RestartProcess(account_id.to_string()));
    }

    pub fn load_older(&self, account_id: &QString, conv_id: &QString) {
        send(Command::LoadOlder {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
        });
    }

    pub fn set_presence_to(&self, account_id: &QString, name: &QString) {
        let n = name.to_string();
        send(Command::SetPresence {
            account: account_id.to_string(),
            name: (n != "auto").then_some(n),
        });
    }

    pub fn create_area(&self, name: &QString) -> QString {
        let id = super::core().map_or_else(String::new, |c| c.create_area(&name.to_string()));
        q(&id)
    }

    pub fn rename_area(&self, area_id: &QString, name: &QString) {
        send(Command::RenameArea(area_id.to_string(), name.to_string()));
    }

    pub fn delete_area(&self, area_id: &QString) {
        send(Command::DeleteArea(area_id.to_string()));
    }

    pub fn select_area(&self, area_id: &QString) {
        send(Command::SelectArea(area_id.to_string()));
    }

    pub fn select_conversation(&self, account_id: &QString, conv_id: &QString) {
        send(Command::Select {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
        });
    }

    pub fn send_message(&self, account_id: &QString, conv_id: &QString, text: &QString) {
        send(Command::Send {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
            text: text.to_string(),
        });
    }

    pub fn unlock_external(&self, account_id: &QString, conv_id: &QString, message_id: &QString) {
        send(Command::UnlockExternal {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
            message: message_id.to_string(),
        });
    }

    pub fn external_content_allowed(
        &self,
        account_id: &QString,
        conv_id: &QString,
        message_id: &QString,
    ) -> bool {
        super::core().is_some_and(|c| {
            c.external_allowed(
                &account_id.to_string(),
                &conv_id.to_string(),
                &message_id.to_string(),
            )
        })
    }

    pub fn security_details(&self, account_id: &QString, conv_id: &QString) -> QString {
        let json = super::core().map_or_else(
            || "{}".to_string(),
            |c| c.security_details(&account_id.to_string(), &conv_id.to_string()),
        );
        q(&json)
    }

    pub fn set_require_quantum_safe_to(&self, on: bool) {
        send(Command::SetRequireQuantumSafe(on));
    }

    pub fn set_load_external_on_click_to(&self, on: bool) {
        send(Command::SetLoadExternalOnClick(on));
    }

    pub fn set_notification_hide_content_to(&self, on: bool) {
        send(Command::SetNotificationHideContent(on));
    }

    pub fn set_calls_hide_ip_to(&self, on: bool) {
        send(Command::SetCallsHideIp(on));
    }

    pub fn load_data_sheet(&self, account_id: &QString) {
        send(Command::LoadDataSheet(account_id.to_string()));
    }

    pub fn set_feature_enabled(&self, account_id: &QString, feature: &QString, enabled: bool) {
        send(Command::SetFeatureEnabled {
            account: account_id.to_string(),
            feature: feature.to_string(),
            enabled,
        });
    }

    pub fn clear_traffic_log(&self) {
        send(Command::ClearTraffic);
    }

    pub fn delete_all_local_data(&self) {
        send(Command::DeleteAllLocalData);
    }

    pub fn set_language_to(&self, code: &QString) {
        send(Command::SetLanguage(code.to_string()));
    }

    pub fn set_theme_to(&self, name: &QString) {
        send(Command::SetTheme(name.to_string()));
    }

    pub fn set_accent_to(&self, color: &QString) {
        send(Command::SetAccent(color.to_string()));
    }

    pub fn set_ui(&self, key: &QString, value: &QString) {
        send(Command::SetUi(key.to_string(), value.to_string()));
    }

    pub fn select_second(&self, account_id: &QString, conv_id: &QString) {
        send(Command::SelectSecond {
            account: account_id.to_string(),
            conversation: conv_id.to_string(),
        });
    }

    pub fn focus_pane(&self, pane: i32) {
        send(Command::FocusPane(u8::from(pane == 1)));
    }

    pub fn clear_error(&self) {
        send(Command::ClearError);
    }
}
