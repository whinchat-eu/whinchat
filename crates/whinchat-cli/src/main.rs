// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `whinchat-cli`: sign in, list conversations, read and send messages, set
//! availability and watch events. It talks to the backend through the
//! `Backend` trait only. Tokens are kept in the desktop keyring only.

mod output;

use std::io::Write;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use futures::StreamExt;
use serde_json::Value;
use whinchat_backend_corp::CorpBackend;
use whinchat_backend_corp::config::{Config, TokenStorage, keyring_disabled, token_storage};
use whinchat_protocol::{AccountId, AccountKind, Backend, ConversationId, Presence, SignInMethod};

#[derive(Parser)]
#[command(
    name = "whinchat-cli",
    version,
    about = "Command-line interface to Whinchat"
)]
struct Cli {
    /// Use this profile (a separate sign-in); letters, digits, - and _.
    #[arg(long, global = true)]
    profile: Option<String>,
    /// Print JSON (one object per line for lists and events).
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in.
    Login {
        /// Kind of account.
        #[arg(long, value_enum, default_value = "personal")]
        kind: Kind,
        /// Open the sign-in page in a browser instead of typing a code.
        #[arg(long)]
        browser: bool,
    },
    /// Sign out and remove the stored sign-in.
    Logout,
    /// Show the signed-in accounts.
    Accounts,
    /// List conversations.
    Chats {
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Read the latest messages of a conversation (`notes` for the notes).
    Read {
        conversation: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Send a message (`-` reads it from standard input).
    Send {
        conversation: String,
        text: Vec<String>,
    },
    /// Show or set your availability.
    Presence {
        /// Omit to show it.
        #[arg(value_enum)]
        set: Option<Status>,
    },
    /// Print events as they arrive (Ctrl+C ends).
    Watch,
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Personal,
    Work,
}

#[derive(Clone, Copy, ValueEnum)]
enum Status {
    Available,
    Busy,
    Dnd,
    Away,
    Brb,
    Offline,
    /// Hand it back to the service.
    Auto,
}

impl Status {
    fn presence(self) -> Option<Presence> {
        Some(match self {
            Self::Available => Presence::Available,
            Self::Busy => Presence::Busy,
            Self::Dnd => Presence::DoNotDisturb,
            Self::Away => Presence::Away,
            Self::Brb => Presence::BeRightBack,
            Self::Offline => Presence::Offline,
            Self::Auto => return None,
        })
    }
}

fn main() {
    let cli = Cli::parse();
    if let Err(e) = prepare(&cli).and_then(|()| run(cli)) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

/// Checks and environment that must be settled before any thread starts.
fn prepare(cli: &Cli) -> Result<()> {
    // Tokens live in the keyring only: refuse the library's file option,
    // read the way the library reads it.
    if keyring_disabled() {
        bail!("WHINCHAT_NO_KEYRING is set; this program keeps tokens in the keyring only");
    }
    // The backend runs in this process: it uses the direct keyring.
    whinchat_keyring::DirectStore::install();
    if let Some(p) = &cli.profile {
        let ok = !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !ok {
            bail!("a profile name has letters, digits, - and _ only");
        }
        // SAFETY: still single-threaded; the runtime starts in `run`.
        unsafe { std::env::set_var("WHINCHAT_PROFILE", p) };
    }
    Ok(())
}

fn run(cli: Cli) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("WHINCHAT_LOG")
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("error")),
        )
        // Secrets never reach the terminal, whatever the log level.
        .with_writer(whinchat_backend_corp::redact::Scrubbed(std::io::stderr))
        .init();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(dispatch(cli))
}

/// The tokens must be in the keyring; anything else would leave them on
/// disk or lose them at exit.
fn ensure_keyring() -> Result<()> {
    Config::load().context("could not read the configuration")?;
    match token_storage() {
        TokenStorage::Keyring => Ok(()),
        _ => bail!(
            "the desktop keyring (Secret Service) is not available; \
             start one (for example GNOME Keyring or KeePassXC) and sign in again"
        ),
    }
}

fn conversation_id(arg: &str) -> ConversationId {
    ConversationId(if arg == "notes" { "48:notes" } else { arg }.to_string())
}

fn print(json: bool, value: &Value, text: &str) {
    if json {
        println!("{value}");
    } else {
        println!("{text}");
    }
}

/// The account this process works with.
async fn me(backend: &dyn Backend) -> Result<AccountId> {
    let list = backend.accounts().await?;
    Ok(list
        .into_iter()
        .next()
        .ok_or_else(|| {
            whinchat_protocol::Error::new(
                whinchat_protocol::ErrorKind::NotSignedIn,
                "not signed in",
            )
        })?
        .id)
}

async fn dispatch(cli: Cli) -> Result<()> {
    let backend: Box<dyn Backend> = Box::new(CorpBackend::new());
    let json = cli.json;
    match cli.command {
        Command::Login { kind, browser } => login(&*backend, kind, browser, json).await,
        Command::Logout => {
            backend.sign_out(&me(&*backend).await?).await?;
            println!("signed out");
            Ok(())
        }
        Command::Accounts => {
            let list = backend.accounts().await?;
            if list.is_empty() && !json {
                println!("no account is signed in");
            }
            for a in &list {
                print(json, &output::account_json(a), &output::account_text(a));
            }
            Ok(())
        }
        Command::Chats { limit } => {
            ensure_keyring()?;
            for c in backend.conversations(&me(&*backend).await?, limit).await? {
                print(
                    json,
                    &output::conversation_json(&c),
                    &output::conversation_text(&c),
                );
            }
            Ok(())
        }
        Command::Read {
            conversation,
            limit,
        } => {
            ensure_keyring()?;
            let id = conversation_id(&conversation);
            for m in backend.messages(&me(&*backend).await?, &id, limit).await? {
                print(json, &output::message_json(&m), &output::message_text(&m));
            }
            Ok(())
        }
        Command::Send { conversation, text } => {
            ensure_keyring()?;
            let body = if text.len() == 1 && text[0] == "-" {
                let mut s = String::new();
                tokio::io::AsyncReadExt::read_to_string(&mut tokio::io::stdin(), &mut s).await?;
                s
            } else {
                text.join(" ")
            };
            backend
                .send_message(
                    &me(&*backend).await?,
                    &conversation_id(&conversation),
                    body.trim_end(),
                )
                .await?;
            println!("sent");
            Ok(())
        }
        Command::Presence { set } => {
            ensure_keyring()?;
            if let Some(s) = set {
                backend
                    .set_presence(&me(&*backend).await?, s.presence())
                    .await?;
                println!("set");
            } else {
                let p = backend.presence(&me(&*backend).await?).await?;
                let name = output::presence_name(p);
                print(json, &serde_json::json!({ "presence": name }), name);
            }
            Ok(())
        }
        Command::Watch => {
            ensure_keyring()?;
            let mut events = backend.events(&me(&*backend).await?).await?;
            // One listener for the whole run: a Ctrl+C while an event is
            // printed would be lost with a new listener per turn.
            let ctrl_c = tokio::signal::ctrl_c();
            tokio::pin!(ctrl_c);
            loop {
                tokio::select! {
                    next = events.next() => match next {
                        Some(e) => {
                            print(json, &output::event_json(&e), &output::event_text(&e));
                            std::io::stdout().flush()?;
                        }
                        None => return Ok(()),
                    },
                    _ = &mut ctrl_c => return Ok(()),
                }
            }
        }
    }
}

async fn login(backend: &dyn Backend, kind: Kind, browser: bool, json: bool) -> Result<()> {
    let account_kind = match kind {
        Kind::Personal => AccountKind::Personal,
        Kind::Work => AccountKind::Work,
    };
    let method = if browser {
        SignInMethod::Browser
    } else {
        SignInMethod::DeviceCode
    };
    let prompt = backend.begin_sign_in(method, account_kind).await?;
    let response = if prompt.needs_response {
        println!("Open this page in a browser and sign in:\n{}\n", prompt.url);
        println!("When the page shows no more sign-in, copy the address of the");
        println!("browser's address bar and paste it here, then press Enter.");
        println!("If the address has no \"#code=\" part (the page removes it), take the");
        println!("\"Location\" value of the last redirect from the browser's developer");
        println!("tools (Network tab, \"Preserve log\"), or use the device code instead:");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        Some(line.trim().to_string())
    } else {
        println!(
            "Open {} and enter the code {}",
            prompt.url,
            prompt.user_code.as_deref().unwrap_or("")
        );
        println!("Waiting for the sign-in ...");
        None
    };
    let account = backend
        .complete_sign_in(&prompt, response.as_deref())
        .await?;
    if let Err(e) = ensure_keyring() {
        // Do not leave a sign-in that is not in the keyring behind.
        let _ = backend.sign_out(&account.id).await;
        return Err(e);
    }
    print(
        json,
        &output::account_json(&account),
        &format!("signed in: {}", output::account_text(&account)),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn notes_is_an_alias() {
        assert_eq!(conversation_id("notes").0, "48:notes");
        assert_eq!(conversation_id("19:x").0, "19:x");
    }

    #[test]
    fn auto_hands_the_status_back() {
        assert_eq!(Status::Auto.presence(), None);
        assert_eq!(Status::Dnd.presence(), Some(Presence::DoNotDisturb));
    }
}
