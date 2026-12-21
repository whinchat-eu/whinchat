//! The worker's loop: read a request, check it, hand the text to the engine, write the answer.
//! The same function runs in the process (`whinchat-translate`) and in tests (with pipes and
//! the fake engine). It never panics on any input and never writes more than the frame limits.

use std::io::{Read, Write};
use std::path::Path;

use crate::engine::{Engine, EngineError};
use crate::proto::{
    FrameError, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, MAX_TEXT_BYTES, Refusal, Request, Response,
    plain_name, read_frame, write_frame,
};

/// Answers requests from `input` until it ends. `models` is the folder that holds one folder per
/// installed model.
///
/// # Errors
/// [`FrameError`] when the stream is broken (a bad frame ends the worker: the interface starts
/// a new one).
pub fn serve<R: Read, W: Write>(
    input: &mut R,
    output: &mut W,
    models: &Path,
    engine: &mut dyn Engine,
) -> Result<(), FrameError> {
    while let Some(Request::Translate { id, model, text }) = read_frame(input, MAX_REQUEST_BYTES)? {
        let response = match check(models, &model, &text) {
            Err(why) => Response::Refused { id, why },
            Ok(dir) => match engine.translate(&dir, &model, &text) {
                Ok(t) if t.len() <= MAX_TEXT_BYTES * 4 && !t.trim().is_empty() => {
                    Response::Translated { id, text: t }
                }
                Ok(t) if t.trim().is_empty() => Response::Refused {
                    id,
                    why: Refusal::Engine,
                },
                Ok(_) | Err(EngineError::TooLarge) => Response::Refused {
                    id,
                    why: Refusal::TooLarge,
                },
                Err(EngineError::Timeout) => Response::Refused {
                    id,
                    why: Refusal::Timeout,
                },
                Err(EngineError::Failed) => Response::Refused {
                    id,
                    why: Refusal::Engine,
                },
            },
        };
        write_frame(output, &response, MAX_RESPONSE_BYTES)?;
    }
    Ok(())
}

fn check(models: &Path, model: &str, text: &str) -> Result<std::path::PathBuf, Refusal> {
    if !plain_name(model) || text.trim().is_empty() {
        return Err(Refusal::BadRequest);
    }
    if text.len() > MAX_TEXT_BYTES {
        return Err(Refusal::TooLarge);
    }
    let dir = models.join(model);
    // A link in place of the folder is not followed (the worker may read below `models` only).
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if m.is_dir() => Ok(dir),
        _ => Err(Refusal::NoModel),
    }
}
