//! The stepwise sign-in (Telegram: phone number, code, password) and the
//! device verification (Matrix: emoji comparison), against the fake backend.
//! No real service is contacted; the inputs below are synthetic.

use serde_json::Value;
use whinchat_protocol::{VerificationEmoji, VerificationInfo, VerificationState};

use super::*;

const PHONE: &str = "+490000 1112223";
const CODE: &str = "7654321";
const SECRET: &str = "Demo Two-Step Secret";

fn telegram() -> Arc<FakeFactory> {
    let factory = FakeFactory::with_id(&[], "telegram");
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        *f.prompt.lock().unwrap() = step_prompt("phone");
    }));
    factory
}

fn step_prompt(step: &str) -> SignInPrompt {
    SignInPrompt {
        id: 3,
        method: SignInMethod::DeviceCode,
        url: String::new(),
        user_code: Some(step.into()),
        expires_in_secs: None,
        needs_response: false,
        hint: String::new(),
    }
}

fn next(step: &str) -> std::result::Result<SignInOutcome, ErrorKind> {
    Ok(SignInOutcome::Next(step_prompt(step)))
}

fn begin(h: &Harness) {
    h.send(Command::BeginStepwiseSignIn {
        backend: "telegram".into(),
    });
}

fn input(text: &str) -> Command {
    Command::ContinueSignIn(Password(text.into()))
}

#[tokio::test]
async fn telegram_is_offered_as_a_stepwise_and_experimental_backend() {
    let factory = telegram();
    let h = start("stepwise-info", &factory);
    let info: Value = serde_json::from_str(&h.core.snapshot().backends_json).unwrap();
    assert_eq!(info[0]["id"], "telegram");
    assert_eq!(info[0]["stepwise"], true);
    assert_eq!(info[0]["experimental"], true);
    assert_eq!(info[0]["needsServer"], false);
    // Only Telegram is marked, and only Telegram is stepwise.
    for id in ["corp", "talk", "matrix"] {
        let b = BackendInfo::of(id);
        assert!(!b.stepwise && !b.experimental, "{id}");
    }
}

#[tokio::test]
async fn the_steps_go_phone_code_password_and_every_input_goes_out_once_and_stays_nowhere() {
    let factory = telegram();
    let h = start("stepwise-flow", &factory);
    let cmds = [input(PHONE), input(CODE), input(SECRET)];
    // The commands never print what they carry.
    for c in &cmds {
        let shown = format!("{c:?}");
        assert!(
            ![PHONE, CODE, SECRET].iter().any(|s| shown.contains(s)),
            "{shown}"
        );
    }
    begin(&h);
    let s = h.until("phone", |s| s.sign_in_state == "step").await;
    assert_eq!(
        (s.sign_in_step.as_str(), s.sign_in_backend.as_str()),
        ("phone", "telegram")
    );
    assert!(
        h.core.accounts_rows().is_empty(),
        "no account before the end"
    );
    let f = factory.newest();
    {
        let mut steps = f.steps.lock().unwrap();
        steps.push_back(next("code"));
        steps.push_back(next("password"));
        steps.push_back(Ok(SignInOutcome::Done(account("tg1", "Demo Telegram"))));
    }
    let [phone, code, secret] = cmds;
    h.send(phone);
    h.until("code", |s| s.sign_in_step == "code").await;
    h.send(code);
    h.until("password", |s| s.sign_in_step == "password").await;
    h.send(secret);
    let s = h.until("done", |s| s.sign_in_state == "done").await;
    assert_eq!(s.sign_in_step, "");
    assert_eq!(
        *f.inputs.lock().unwrap(),
        [
            ("phone".to_string(), PHONE.to_string()),
            ("code".to_string(), CODE.to_string()),
            ("password".to_string(), SECRET.to_string()),
        ]
    );
    // The call log, the snapshot, the rows and every stored file are free of them.
    let all = format!("{s:?} {:?} {:?}", h.core.accounts_rows(), f.calls());
    for secret in [PHONE, CODE, SECRET] {
        assert!(!all.contains(secret), "{secret}");
    }
    until_ok("stored", || h.dir.join("gui-accounts.json").exists()).await;
    let stored = std::fs::read_dir(&h.dir)
        .unwrap()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .collect::<String>();
    for secret in [PHONE, CODE, SECRET] {
        assert!(!stored.contains(secret), "no file holds {secret}");
    }
    let row = h.core.accounts_rows().remove(0);
    assert_eq!(row.backend, "telegram");
    assert_eq!(row.name, "Demo Telegram");
}

#[tokio::test]
async fn a_wrong_input_keeps_the_step_and_says_so_then_the_right_one_goes_on() {
    let factory = telegram();
    let h = start("stepwise-wrong", &factory);
    begin(&h);
    h.until("phone", |s| s.sign_in_state == "step").await;
    let f = factory.newest();
    {
        let mut steps = f.steps.lock().unwrap();
        steps.push_back(Err(ErrorKind::InvalidInput));
        steps.push_back(Err(ErrorKind::RateLimited));
        steps.push_back(next("code"));
    }
    h.send(input("not a number"));
    let s = h.until("refused", |s| !s.error_text.is_empty()).await;
    assert_eq!(
        (s.sign_in_state.as_str(), s.sign_in_step.as_str()),
        ("step", "phone"),
        "the same step stays"
    );
    assert!(s.error_text.contains("not accepted"), "{}", s.error_text);
    h.send(input(PHONE));
    let s = h
        .until("limited", |s| s.error_text.contains("limiting"))
        .await;
    assert_eq!(s.sign_in_step, "phone");
    h.send(input(PHONE));
    let s = h.until("code", |s| s.sign_in_step == "code").await;
    assert!(s.error_text.is_empty(), "the next step starts clean");
    assert_eq!(f.inputs.lock().unwrap().len(), 3);
    assert!(
        factory.removed.lock().unwrap().is_empty(),
        "the sign-in lives on"
    );
}

#[tokio::test]
async fn the_hint_and_the_resend_countdown_come_with_the_step_and_survive_a_wrong_input() {
    let factory = telegram();
    let h = start("stepwise-info-extras", &factory);
    begin(&h);
    h.until("phone", |s| s.sign_in_state == "step").await;
    let f = factory.newest();
    let with = |step: &str, hint: &str, wait: Option<u64>| {
        let mut p = step_prompt(step);
        p.hint = hint.into();
        p.expires_in_secs = wait;
        Ok(SignInOutcome::Next(p))
    };
    {
        let mut steps = f.steps.lock().unwrap();
        steps.push_back(with("code", "", Some(60)));
        steps.push_back(Err(ErrorKind::InvalidInput));
        steps.push_back(with("password", "your first pet", None));
    }
    let info = |h: &Harness| -> Value {
        serde_json::from_str(&h.core.snapshot().sign_in_info).unwrap_or(Value::Null)
    };
    let now_ms = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
    };
    let before = now_ms();
    h.send(input(PHONE));
    h.until("code", |s| s.sign_in_step == "code").await;
    let first = info(&h);
    let at = first["resendAt"].as_i64().unwrap();
    assert!(at >= before + 60_000 && at <= now_ms() + 60_000, "{first}");
    assert_eq!(first["hint"], "");
    // A wrong code: the step and its countdown stay as they were.
    h.send(input("0"));
    h.until("refused", |s| !s.error_text.is_empty()).await;
    assert_eq!(info(&h), first);
    // The password step has the hint and offers no resend.
    h.send(input(CODE));
    h.until("password", |s| s.sign_in_step == "password").await;
    assert_eq!(
        info(&h),
        serde_json::json!({"hint": "your first pet", "resendAt": 0})
    );
    h.send(Command::CancelSignIn);
    let s = h.until("idle", |s| s.sign_in_state == "idle").await;
    assert_eq!(s.sign_in_info, "");
}

#[tokio::test]
async fn a_second_input_while_one_is_under_way_is_ignored() {
    let factory = telegram();
    let h = start("stepwise-double", &factory);
    begin(&h);
    h.until("phone", |s| s.sign_in_state == "step").await;
    let f = factory.newest();
    f.steps.lock().unwrap().push_back(next("code"));
    h.send(input(PHONE));
    h.send(input(PHONE));
    h.until("code", |s| s.sign_in_step == "code").await;
    assert_eq!(f.inputs.lock().unwrap().len(), 1, "one input, one call");
}

#[tokio::test]
async fn a_backend_that_is_not_set_up_or_has_no_tdlib_says_what_to_do() {
    for (kind, word) in [
        (ErrorKind::SignInBlocked, "docs/telegram.md"),
        (ErrorKind::Unsupported, "TDLib"),
    ] {
        let factory = FakeFactory::with_id(&[], "telegram");
        *factory.setup.lock().unwrap() = Some(Box::new(move |f| {
            *f.begin_error.lock().unwrap() = Some(kind);
        }));
        let h = start("stepwise-blocked", &factory);
        begin(&h);
        let s = h.until("failed", |s| s.sign_in_state == "failed").await;
        assert!(s.error_text.contains(word), "{kind:?}: {}", s.error_text);
        assert_eq!(s.sign_in_step, "");
        until_ok("profile removed", || {
            !factory.removed.lock().unwrap().is_empty()
        })
        .await;
        assert!(h.account_ids().is_empty());
        h.send(Command::CancelSignIn);
        let s = h.until("idle", |s| s.sign_in_state == "idle").await;
        assert!(
            s.error_text.is_empty(),
            "leaving the failure clears its text"
        );
    }
}

#[tokio::test]
async fn an_expired_code_or_an_unknown_step_ends_the_sign_in_cleanly() {
    let factory = telegram();
    let h = start("stepwise-expired", &factory);
    begin(&h);
    h.until("phone", |s| s.sign_in_state == "step").await;
    factory
        .newest()
        .steps
        .lock()
        .unwrap()
        .push_back(Err(ErrorKind::SignInExpired));
    h.send(input(CODE));
    let s = h.until("failed", |s| s.sign_in_state == "failed").await;
    assert!(s.error_text.contains("expired"), "{}", s.error_text);
    until_ok("profile removed", || {
        !factory.removed.lock().unwrap().is_empty()
    })
    .await;

    // A step the interface does not know is not guessed at.
    let factory = FakeFactory::with_id(&[], "telegram");
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        *f.prompt.lock().unwrap() = step_prompt("email");
    }));
    let h = start("stepwise-unknown", &factory);
    begin(&h);
    h.until("failed", |s| s.sign_in_state == "failed").await;
    assert!(h.account_ids().is_empty());
}

#[tokio::test]
async fn cancelling_a_step_leaves_no_account_and_no_profile() {
    let factory = telegram();
    let h = start("stepwise-cancel", &factory);
    begin(&h);
    h.until("phone", |s| s.sign_in_state == "step").await;
    h.send(Command::CancelSignIn);
    let s = h.until("idle", |s| s.sign_in_state == "idle").await;
    assert_eq!(s.sign_in_step, "");
    until_ok("profile removed", || {
        !factory.removed.lock().unwrap().is_empty()
    })
    .await;
    // An input after the cancel has nowhere to go.
    h.send(input(PHONE));
    h.idle().await;
    assert!(factory.newest().inputs.lock().unwrap().is_empty());
    assert!(h.account_ids().is_empty());
}

#[tokio::test]
async fn only_a_stepwise_backend_starts_a_stepwise_sign_in() {
    let factory = FakeFactory::new(&[]);
    let h = start("stepwise-refused", &factory);
    h.send(Command::BeginStepwiseSignIn {
        backend: "corp".into(),
    });
    h.until("refused", |s| s.sign_in_state == "failed").await;
    assert!(factory.made().is_empty(), "no instance was made");
    // An input without a sign-in is nothing.
    h.send(input("x"));
    h.idle().await;
}

// ---- device verification ----

fn verifying() -> (Arc<FakeFactory>, Harness) {
    let factory = FakeFactory::new(&["p1"]);
    *factory.setup.lock().unwrap() = Some(Box::new(|f| {
        f.caps.lock().unwrap().device_verification = true;
    }));
    let h = start("verification", &factory);
    (factory, h)
}

fn verify_json(h: &Harness) -> Value {
    serde_json::from_str(&h.core.snapshot().verify_json).unwrap()
}

fn event(id: &str, state: VerificationState) -> Event {
    Event::Verification(VerificationInfo {
        id: VerificationId(id.into()),
        with: AccountId("p1-acct".into()),
        state,
    })
}

fn emojis() -> Vec<VerificationEmoji> {
    ["Dog", "Cat", "Lion", "Horse", "Unicorn", "Pig", "Elephant"]
        .iter()
        .map(|d| VerificationEmoji {
            symbol: format!("<{d}>"),
            description: (*d).into(),
        })
        .collect()
}

#[tokio::test]
async fn a_verification_runs_from_the_request_to_done() {
    let (factory, h) = verifying();
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    assert_eq!(verify_json(&h)["state"], "idle");
    assert!(h.core.accounts_rows()[0].cap_verification);
    h.send(Command::StartVerification("corp:p1".into()));
    h.until("waiting", |s| {
        s.verify_json.contains(r#""state":"waiting""#)
    })
    .await;
    assert!(
        f.calls()
            .contains(&"start_verification p1-acct p1-acct".to_string()),
        "the own account: another device of it"
    );
    f.emit(event("v1", VerificationState::Ready));
    h.until("ready", |s| s.verify_json.contains(r#""state":"ready""#))
        .await;
    f.emit(event("v1", VerificationState::EmojisReady(emojis())));
    h.until("emojis", |s| s.verify_json.contains(r#""state":"emojis""#))
        .await;
    let v = verify_json(&h);
    assert_eq!(v["emojis"].as_array().unwrap().len(), 7);
    assert_eq!(v["emojis"][0]["symbol"], "<Dog>");
    assert_eq!(v["emojis"][6]["description"], "Elephant");
    assert_eq!(v["account"], "corp:p1");
    h.send(Command::ConfirmVerification("corp:p1".into(), true));
    until_ok("confirmed at the backend", || {
        f.calls()
            .contains(&"confirm_verification v1 true".to_string())
    })
    .await;
    f.emit(event("v1", VerificationState::Confirmed));
    h.until("confirmed", |s| {
        s.verify_json.contains(r#""state":"confirmed""#)
    })
    .await;
    f.emit(event("v1", VerificationState::Done));
    h.until("done", |s| s.verify_json.contains(r#""state":"done""#))
        .await;
    assert!(verify_json(&h)["emojis"].as_array().unwrap().is_empty());
    h.send(Command::CloseVerification);
    h.until("idle", |s| s.verify_json.contains(r#""state":"idle""#))
        .await;
    assert!(
        f.calls()
            .iter()
            .all(|c| !c.starts_with("cancel_verification")),
        "a finished verification is not cancelled"
    );
}

#[tokio::test]
async fn no_match_is_sent_and_a_cancelled_verification_shows_its_reason() {
    let (factory, h) = verifying();
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.send(Command::StartVerification("corp:p1".into()));
    h.until("waiting", |s| {
        s.verify_json.contains(r#""state":"waiting""#)
    })
    .await;
    f.emit(event("v1", VerificationState::EmojisReady(emojis())));
    h.until("emojis", |s| s.verify_json.contains(r#""state":"emojis""#))
        .await;
    h.send(Command::ConfirmVerification("corp:p1".into(), false));
    until_ok("mismatch at the backend", || {
        f.calls()
            .contains(&"confirm_verification v1 false".to_string())
    })
    .await;
    f.emit(event(
        "v1",
        VerificationState::Cancelled {
            reason: "The emoji did not match".into(),
        },
    ));
    h.until("cancelled", |s| {
        s.verify_json.contains(r#""state":"cancelled""#)
    })
    .await;
    let v = verify_json(&h);
    assert_eq!(v["reason"], "The emoji did not match");
    assert!(v["emojis"].as_array().unwrap().is_empty());
    // Another try starts clean.
    h.send(Command::StartVerification("corp:p1".into()));
    h.until("again", |s| s.verify_json.contains(r#""state":"waiting""#))
        .await;
    assert_eq!(verify_json(&h)["reason"], "");
}

#[tokio::test]
async fn an_incoming_request_is_taken_when_nothing_runs_and_accepted_on_demand() {
    let (factory, h) = verifying();
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    f.emit(event("v9", VerificationState::Requested));
    h.until("requested", |s| {
        s.verify_json.contains(r#""state":"requested""#)
    })
    .await;
    assert_eq!(verify_json(&h)["account"], "corp:p1");
    h.send(Command::AcceptVerification("corp:p1".into()));
    until_ok("accepted at the backend", || {
        f.calls().contains(&"accept_verification v9".to_string())
    })
    .await;
    // Another flow does not take over a running one.
    f.emit(event("v10", VerificationState::Requested));
    f.emit(event("v9", VerificationState::Ready));
    h.until("ready", |s| s.verify_json.contains(r#""state":"ready""#))
        .await;
    f.emit(event("v10", VerificationState::EmojisReady(emojis())));
    f.emit(event("v9", VerificationState::Confirmed));
    h.until("confirmed", |s| {
        s.verify_json.contains(r#""state":"confirmed""#)
    })
    .await;
    assert!(verify_json(&h)["emojis"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_failed_call_is_shown_and_a_backend_without_verification_is_refused() {
    let (factory, h) = verifying();
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    *f.verification_error.lock().unwrap() = Some(ErrorKind::NotFound);
    h.send(Command::StartVerification("corp:p1".into()));
    h.until("failed", |s| s.verify_json.contains(r#""state":"failed""#))
        .await;
    assert!(!verify_json(&h)["error"].as_str().unwrap().is_empty());
    // An error of a call while it runs leaves the verification where it is.
    *f.verification_error.lock().unwrap() = None;
    h.send(Command::StartVerification("corp:p1".into()));
    h.until("waiting", |s| {
        s.verify_json.contains(r#""state":"waiting""#)
    })
    .await;
    *f.verification_error.lock().unwrap() = Some(ErrorKind::Service);
    h.send(Command::ConfirmVerification("corp:p1".into(), true));
    h.until("error", |s| {
        !verify_json_of(s)["error"].as_str().unwrap().is_empty()
    })
    .await;
    assert_eq!(verify_json(&h)["state"], "waiting");

    // No capability: refused without a call.
    let factory = FakeFactory::new(&["p2"]);
    let h = start("verification-none", &factory);
    h.ready(&["p2"]).await;
    assert!(!h.core.accounts_rows()[0].cap_verification);
    h.send(Command::StartVerification("corp:p2".into()));
    h.until("failed", |s| s.verify_json.contains(r#""state":"failed""#))
        .await;
    assert!(
        factory
            .fake("p2")
            .calls()
            .iter()
            .all(|c| !c.starts_with("start_verification"))
    );
}

fn verify_json_of(s: &Snapshot) -> Value {
    serde_json::from_str(&s.verify_json).unwrap()
}

#[tokio::test]
async fn closing_the_dialog_ends_a_running_verification_and_signing_out_forgets_it() {
    let (factory, h) = verifying();
    h.ready(&["p1"]).await;
    let f = factory.fake("p1");
    h.send(Command::StartVerification("corp:p1".into()));
    h.until("waiting", |s| {
        s.verify_json.contains(r#""state":"waiting""#)
    })
    .await;
    h.send(Command::CloseVerification);
    h.until("idle", |s| s.verify_json.contains(r#""state":"idle""#))
        .await;
    until_ok("cancelled at the backend", || {
        f.calls().contains(&"cancel_verification v1".to_string())
    })
    .await;

    // Cancelling from the dialog says "cancelled" even if the service never does.
    h.send(Command::StartVerification("corp:p1".into()));
    h.until("waiting", |s| {
        s.verify_json.contains(r#""state":"waiting""#)
    })
    .await;
    h.send(Command::CancelVerification("corp:p1".into()));
    h.until("cancelled", |s| {
        s.verify_json.contains(r#""state":"cancelled""#)
    })
    .await;

    h.send(Command::StartVerification("corp:p1".into()));
    h.until("waiting", |s| {
        s.verify_json.contains(r#""state":"waiting""#)
    })
    .await;
    h.send(Command::SignOut("corp:p1".into()));
    h.until("idle", |s| s.verify_json.contains(r#""state":"idle""#))
        .await;
}
