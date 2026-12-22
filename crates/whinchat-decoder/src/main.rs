//! `whinchat-decoder`: decodes untrusted images, link-preview pages and
//! attachment headers for the interface, inside the tightest sandbox of the
//! app (no network, no files, no new processes). It reads framed requests on
//! standard input and answers on standard output; see
//! `whinchat_ipc::decoder` and `docs/sandbox.md`.
//!
//! It puts the sandbox on itself before it reads the first byte and refuses
//! to run when the system cannot enforce it.

#[cfg(unix)]
use whinchat_decoder::{attachment, image_ops, page, preview, qr, voice};

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::io::{BufReader, BufWriter};
    use std::process::ExitCode;

    use whinchat_ipc::decoder::{
        Refusal, Request, Response, ResponseFrame, read_request, write_response,
    };

    std::panic::set_hook(Box::new(|info| {
        let at = info
            .location()
            .map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
        eprintln!("whinchat-decoder: internal error at {at}");
    }));
    // Only standard input and output: a descriptor leaked by the parent would
    // stay readable and writable inside the sandbox.
    // SAFETY: first thing in `main`; nothing was opened and no thread exists yet.
    unsafe { whinchat_sandbox::close_inherited_fds(None) };
    // Nothing of the environment is needed (the developer switch excepted).
    // SAFETY: nothing else runs yet; the process is single-threaded.
    unsafe { whinchat_sandbox::scrub_env(&["WHINCHAT_SANDBOX"], &[]) };
    let report = match whinchat_sandbox::Profile::decoder().apply() {
        Ok(r) => r,
        Err(e) => {
            // Fail closed: no sandbox, no decoding.
            eprintln!("whinchat-decoder: {e}");
            return ExitCode::from(3);
        }
    };
    let mut input = BufReader::with_capacity(64 * 1024, std::io::stdin().lock());
    let mut output = BufWriter::new(std::io::stdout().lock());
    let ready = ResponseFrame {
        id: 0,
        response: Response::Ready(report),
    };
    if write_response(&mut output, &ready).is_err() {
        return ExitCode::from(4);
    }
    loop {
        let frame = match read_request(&mut input) {
            Ok(Some(f)) => f,
            Ok(None) => return ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("whinchat-decoder: bad request stream ({e})");
                return ExitCode::from(4);
            }
        };
        let response = match frame.request {
            Request::DecodeImage { bytes, max_dim } => {
                image_ops::decode(&bytes, max_dim).map_or_else(Response::Refused, Response::Image)
            }
            Request::LinkPreview { html } => Response::Preview(preview::extract(&html)),
            Request::ParsePreview {
                html,
                image,
                base_url,
            } => page::parse(&html, &image, &base_url)
                .map_or_else(Response::Refused, Response::PreviewParsed),
            Request::DecodeVoice { bytes } => {
                voice::decode(&bytes).map_or_else(Response::Refused, Response::Voice)
            }
            Request::EncodeVoice { pcm } => {
                voice::encode(&pcm).map_or_else(Response::Refused, Response::VoiceEncoded)
            }
            Request::ScanQr {
                width,
                height,
                grey,
            } => qr::scan_grey(width, height, &grey).map_or_else(Response::Refused, Response::Qr),
            Request::ScanQrImage { bytes } => {
                qr::scan_file(&bytes).map_or_else(Response::Refused, Response::Qr)
            }
            Request::CheckAttachment {
                name,
                claimed_mime,
                head,
                size,
            } => {
                if head.len() > whinchat_ipc::decoder::MAX_HEAD_BYTES {
                    Response::Refused(Refusal::BadRequest)
                } else {
                    Response::Attachment(attachment::check(&name, &claimed_mime, &head, size))
                }
            }
        };
        let answer = ResponseFrame {
            id: frame.id,
            response,
        };
        if write_response(&mut output, &answer).is_err() {
            return ExitCode::from(4);
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("whinchat-decoder: Unix only");
    std::process::ExitCode::from(2)
}
