# Pictures, files and voice messages

Three things work with the files of a conversation: the **picture viewer**, the **file gallery**
and **voice messages** (playing and recording). All three keep to the rules of the rest of the
program: nothing is fetched before a click, nothing untrusted is decoded in the interface
process, nothing is stored in the clear.

| Part | Where |
| --- | --- |
| Viewer | `qml/MediaViewer.qml`; the picture comes from `Media.viewImage` |
| Gallery | `qml/MediaGallery.qml`; the list comes from `Media.filesJson` |
| Voice card, recording bar | `qml/VoiceCard.qml`, `qml/VoiceRecorder.qml` |
| Core | `core/hub/media.rs`, `core/state/media.rs`, `core/voice.rs` |
| Bridge, sound devices | `bridge/media.rs` (the `Media` singleton), `cpp/audio_io.cpp` (Qt Multimedia) |
| Decoder process | `whinchat-decoder`: `ogg.rs`, `voice.rs` (requests `DecodeVoice`, `EncodeVoice`) |

## Picture viewer

A click on the preview of a picture (or the "View" button on the card) opens the viewer over the
window. The *full* picture is fetched only then, with the same size limits as a download, and
handed to the decoder process (`DecodeImage`, the limits in `docs/sandbox.md`), which returns a
re-encoded PNG. The interface process never decodes the original: it shows the PNG that came back
and reads nothing but its size from the PNG header. A picture too large for the pipe is asked for
again at a smaller size (3072, then 1280 pixels on the long side). The pictures are kept in
memory (four at a time, 96 MiB at most) and dropped by the panic lock and when the account is
removed.

- Zoom: mouse wheel (around the pointer), pinch, `+` and `-`, the buttons. `0` shows the picture
  whole (never enlarged beyond 100 %), `1` shows it at 100 %. The zoom goes from 10 % to 800 %.
- Pan: drag, the scroll bars, or the arrow keys. When the picture fits, Left and Right go to the
  previous and next picture instead.
- Next and previous: the buttons, Page Up and Page Down, Home and End. The list is the pictures of
  the history that is loaded in the conversation, oldest first.
- Save as: the same folder dialog as the card's download button; the file keeps its cleaned name
  and replaces nothing.
- Esc closes it. Every button has a name for screen readers; the picture has the file name; the
  zoom level is announced as text.

When a picture cannot be shown the viewer says why (too large, not supported, the decoder is not
available, the file could not be fetched). Nothing falls back to decoding it in the interface.

## File gallery

The button in the header of a conversation opens a list of its files, newest first. Pictures show
their preview, voice messages and audio files a microphone or sound icon (and their length once
they were played), everything else a row. Filter: all, pictures, audio, other files. Each row has
"View" (pictures), "Save as" and "Show in the conversation" (scrolls to the message and marks it
for a moment).

Limits, stated plainly: the list is built from the messages that are **loaded** in the open
conversation (the same list the message view shows). Older files appear when older messages are
loaded (scroll up). The message cache stores no attachment ids, so it cannot list files of
messages that are not loaded. The length of an audio file is known only after the file was
played once (it is fetched on a click, never to find out the length). Nothing is stored for the
gallery; it is computed from the message list each time.

## Voice messages

### What counts as a voice message

An attachment of kind audio whose type is `audio/ogg`, `audio/opus` or `application/ogg` or
whose name ends in `.ogg`, `.opus` or `.oga`. The message then shows a voice card instead of
the file card. Other audio (MP3, WAV, Vorbis in Ogg, and so on) stays a plain file that can be
saved. **Only Opus in Ogg can be played**; Vorbis and other codecs are refused with a message
("not supported") and never sent to any decoder.

### Playing

The card has play and pause, the waveform (a click or Left and Right seek, five seconds each),
the time, and the speed (1x, 1.5x, 2x). Pressing play fetches the file (limit 8 MiB), has the
decoder process turn it into mono PCM at 24 kHz with the length and 64 waveform bars, then plays
it. Only one voice message plays at a time. A clip stays in memory (six at a time, 64 MiB at
most) so a second play is instant; the panic lock drops them and stops the sound.

- The speed is made in the interface by resampling with linear interpolation, so the **pitch
  changes** with the speed. (A pitch-keeping stretch is a later improvement.)
- The sound goes out through Qt Multimedia (`QAudioSink`), 48 kHz mono. If no output exists the
  card says so.

### Recording

The microphone button sits in the composer. It is shown only where the account's backend has
`Capabilities::voice_messages` and files.

1. A click opens a dialog that says what happens: the microphone turns on, the recording stays
   in memory, it goes to this conversation as an audio file when sent, it is discarded when
   cancelled, at most 5 minutes. Only "Start recording" opens the microphone. The dialog is shown
   again after every start of the program.
2. While recording, a bar shows a red dot, the time (of 5:00), a level meter and "Cancel" and
   "Send". The microphone closes on Send and Cancel. It also closes, and the recording **pauses**
   and is kept, when the window is minimised or hidden (also to the tray), the pane shows another
   conversation or account, or the screen locks (lock and panic lock): a started recording is
   never dropped without a click. The paused bar shows a pause sign, the time, "Paused, the
   microphone is off" and "Resume", "Cancel" and "Send"; only "Resume" opens the microphone
   again. Other conversations say that a paused voice message waits elsewhere and offer
   "Discard". During the lock the paused recording (at most 5 minutes of PCM) stays in the
   interface's memory, like a draft, so that it is still there after the unlock.
3. Send encodes the recording to Opus in Ogg **in the decoder process** (`EncodeVoice`, 20 kbit/s
   voice profile, so five minutes stay below 1 MiB) and sends it as an inline attachment with
   the length and a waveform. Nothing is written to disk: not the PCM, not the Ogg, not the
   staging folder (a recording is below the inline limit).
4. Under 0.5 seconds Send is off; under 0.1 second the core refuses it.

What is sent where:

| Backend | Recording |
| --- | --- |
| Matrix | `m.audio` with the voice marker (`org.matrix.msc3245.voice`), duration and waveform (matrix-sdk `AttachmentInfo::Voice`). `voice_messages` is on. |
| Telegram (EXPERIMENTAL) | a voice note (`inputMessageVoiceNote`) with duration and waveform. Only tested against the fake TDLib, like the rest of this backend. |
| Corp (Teams), Nextcloud Talk | `voice_messages` is **off**: there is no record button. Their file upload does not know voice messages; a voice file can still be sent with the attach button like any file. |
| OpenPGP conversations | files are not encrypted by OpenPGP here, so no recording is sent in a conversation set to encrypt (the same rule as for every file). |

### Fake devices

`WHINCHAT_FAKE_AUDIO=1` and the `--demo` run use sound devices that play and hear nothing, driven
by a clock; tests use them too. No test opens a real microphone.

## The decoder process and the codec

The two new requests are appended to the decoder protocol (`DecodeVoice`, `EncodeVoice`; the
answers `Voice`, `VoiceEncoded`; see `docs/sandbox.md`). They run in the existing sandbox profile
`decoder` (no network, no files, 12 system calls); no new call was needed, so the sandbox works
with Landlock ABI 8 (no ABI 9 feature is used).

Limits (constants in `whinchat-ipc/src/decoder.rs`): input 8 MiB, 300 s of audio, at most
200 000 Ogg pages, 130 000 packets, 64 KiB per packet; mono or stereo only (Opus mapping family
0). The Ogg container is read by an own, bounded reader (`ogg.rs`): the page checksum is checked,
one logical stream only, consecutive page numbers, a start-of-stream mark on the first page
only; chained streams and data after the end are refused. The client checks the answer against
the limits again (`voice_is_sane`).

**Codec choice.** The Opus codec is `rusty-opus` (pure Rust, BSD-3-Clause, no dependencies) for
both decoding and encoding. Reasons: the decoder process must stay free of C code that parses
hostile input, and it needs no new system library or system call. Checked against libopus:
`ffmpeg` decodes our encoder's output to the exact tone, and our decoder decodes the files of
libopus (Voip, Audio, 60 ms frames, mono and stereo; `tests/data`). The crate `opus-decoder`
(also pure Rust) was tried first and rejected: it panicked on valid libopus hybrid streams.
Findings about `rusty-opus` to know: its README carries advertising and an install count that
cannot be verified; about 190 `unsafe` items exist, in its SIMD kernels, while the packet parser
and the range decoder are safe code. A hostile stream is therefore handled in a process that is
sandboxed, has a 1 GiB address-space limit and a 10 s timeout, and is restarted after a crash.
The alternative is libopus through the `opus` crate (a C system library), which would add a C
parser of hostile bytes to the process.

Fuzzing: target `decoder_voice` (`docs/fuzzing.md`) with seeds; tests with hostile input
(`crates/whinchat-decoder/tests/voice.rs` and `tests/decoder.rs`).

## Privacy

- Nothing is fetched before a click: not a picture for the viewer, not a voice message for
  playing, not the length of an audio file for the gallery.
- The microphone is opened only by "Start recording" in the consent dialog, is visibly on while
  it is (red dot, the text "the microphone is on"), and is closed by every other way out.
- Recordings, pictures and decoded clips live in memory only and are dropped by the panic lock.
  Nothing new is stored on disk, in the cache or in the settings.
- Network use is the existing file fetch and upload (connection log: feature `files`).

## Packaging

Qt Multimedia is a build and run dependency: `qt6-multimedia-dev` (Debian and Ubuntu),
`qt6-qtmultimedia-devel` (Fedora), `qt6-multimedia` (Arch). The Flatpak needs
`--socket=pulseaudio` for sound and microphone; see `docs/packaging.md`. Without a sound output
or microphone the cards say so; nothing else is affected.
