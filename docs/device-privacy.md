# Devices of calls: microphone, speaker, camera, screen

This page says what opens a device, what closes it, what is processed on the way, and what is
not done. It belongs to `docs/calls-architecture.md` (section 6).

## The rule

> A microphone, speaker, camera or screen is open **only while an answered call needs it**, or
> while the person has a **test** running on the settings page. Two exceptions: the speaker also
> plays the ring tone (see `docs/calls.md`, "The ring tone"), and the camera (alone) runs while the
> **scan dialog of a QR code** is open (`docs/keys-and-trust.md`; it closes with the dialog, when
> the window is hidden and on lock).

* **Ringing** (incoming) and **calling** (outgoing) open no microphone, camera or screen. Only the
  speaker opens, for the ring tone or the ringback (if the person did not switch it off, and only
  when the rules let the call ring out loud); it closes when the tone stops. The other devices open
  when a call is past answering: it is answered on this side, or the other side answered (state
  *connecting* or later). A declined, missed or unanswered call never opens a microphone or camera.
* **Hang-up**, a hang-up of the other side, a timeout, a failure: the call leaves the book and the
  devices close in the same step. No device outlives its call.
* **Lock and panic lock** (`hub/privlock.rs`): `DeviceHost::lock_down` closes every device
  synchronously, before the lock returns, and keeps them closed until unlock. The media process
  is stopped in the same step (`MediaClient::stop`: the pipe closes, a process that does not end
  on it is killed two seconds later), without waiting for the calls' actor, which may be waiting
  for a slow server. The calls end right after (`end_all_calls(Block::Privacy)`, logged as
  "blocked for privacy"); the hang-up goes to the server afterwards and nobody waits for its
  answer (20 seconds at most, in the background). While locked, nothing opens: not for a call,
  not for a test. Measured in `the_lock_stops_everything_locally_at_once_while_the_backend_hangs`
  (devices and media process stopped in less than 200 ms while the backend does not answer).
* **Errors**: a microphone or speaker that does not open, or breaks during the call, ends the call
  (`Failed(Device)`) and closes everything. A camera that does not open or breaks only turns the
  video off; the call goes on.
* **Window hidden** (tray, minimised): the camera follows the window that shows it, the call
  window. With the choice *camera off while hidden* (default on) the camera of calls closes while
  no call window is on screen (all minimised, hidden or gone; `CallDevices.setCallWindowHidden`,
  from `CallWindows.qml`) and opens again when one is shown. The main window in the tray does not
  stop it while a call window is shown; the main window ends the settings test and lets a held
  push-to-talk key go (`setWindowHidden`). The call and the microphone go on; use mute or hang up
  to stop the microphone.
* **Mute** drops the microphone's frames before they leave the interface process. The microphone
  stays open for the length of the call (the level and push-to-talk need it). Hang up to close it.
* **Nothing records.** Frames go to the call and are dropped; there is no recording feature, no
  file, no buffer longer than 20 ms of audio on the way to the peer (and one second at most when
  the consumer stalls).

The rule is tested on the devices themselves (`core/tests/devices.rs`, `Probe`: how many devices of
each kind are open), at the level of the hub: accept opens, hang-up closes, lock and panic close at
once, a device error closes, ringing/declined/missed never open a microphone or camera (`tests/ringtone.rs` checks the speaker of the ring).

## The settings test

The settings page can show the microphone's level and a preview of the camera. It starts only on a
click (`CallDevices.testStart(mic, camera)`), ends on `testStop()` (the page calls it when it is
left) and by itself after five minutes, on lock, and when the window is hidden (tray, minimised). It
follows the same rules; it plays nothing. During a call the test shares the call's devices (it
opens no second one).

The **policy** holds in the core, not only on the page: with `calls = "forbidden"` no device opens
for a call or a test (a refused test says so: `calldev-error-policy`), and with
`call_video = "forbidden"` (or `screen_share`) the camera and the screen stay closed while the
microphone test still works (`DeviceHost::set_policy`).

## Choosing and unplugging

* The lists (microphones, speakers, cameras) come from the system (`QMediaDevices`), with a stable
  id (the system's own id, percent-encoded; no secret) and a name. The choice is kept by id in
  `devices.json` beside the settings file (private file, not part of a settings export or import).
* A chosen device that is gone is replaced by the system's default for as long as it is gone
  (`...Missing` says so); when it comes back, it is used again. Plugging a device in or out while a
  call runs re-opens the affected device with the default.
* Opening is always asked of the host, never of Qt directly; the device list changes only
  re-read the lists.

## What is processed (capture path, in the interface process)

The media process gets processed frames only (20 ms, mono, 48 kHz). Three stages, switchable in
the settings (`CallDevices.enableEchoCancel`, `enableNoiseSuppress`, `enableAutoGain`):

| Stage | How | Default | What to know |
|---|---|---|---|
| Noise suppression | RNNoise, ported to Rust (`nnnoiseless`, BSD-3-Clause) | on | Steady, coloured noise (fans, rooms: 40 dB and more in the test); white hiss is reduced only a little (about 6 dB); it does not remove voices of other people. A voice-like signal keeps its level. |
| Echo cancellation | a partitioned frequency-domain adaptive filter, own code (`audioproc.rs`) on `realfft` | on | **Linear only**: it learns the delay and the room's echo (up to 160 ms) from what the speaker plays; it does not remove what the speaker distorts, and there is no residual-echo suppressor. A double-talk guard freezes the learning while you talk; a safety net falls back to the untouched signal if the result would be worse. Tested on a synthetic echo (see the test `the_echo_is_reduced_by_a_measurable_amount`). How it sounds on real speakers and microphones is **not tested** (needs a human). Headphones remove the need. |
| Automatic gain | a slow level follower towards −20 dBFS (+20 dB at most, −12 dB at least) with a soft limiter | off | Moves only while someone speaks (the noise suppressor's speech probability). |

Options that were looked at: the WebRTC audio processing module (best quality, but C++ with
meson/abseil and a patched build in every distribution and in the Flatpak: not taken now; it
remains the upgrade if the own canceller is not good enough in practice), a binding to
SpeexDSP (C, old, weaker), and doing without. A stage that is off costs nothing.

## Push-to-talk

`CallDevices.enablePushToTalk(true)` and a key (`choosePttKey`: `Space`, a letter, a digit, `F1` to
`F12`, `Control`, `Shift`, `Alt` or `CapsLock`). With it on, the microphone sends only while the
key is held. The key counts **only while a call window has the keyboard**: QML calls
`CallDevices.pttPressed(true/false)` from `Keys.onPressed`/`onReleased` (not for auto-repeat),
and on losing the focus. There is **no global key grab**, no portal *GlobalShortcuts*, no evdev:
nothing listens when the window does not have the keyboard. The held key is forgotten when the
window is hidden, when the lock comes and when the switch is turned off. The gate fades over
20 ms instead of clicking.

## Bridge API (`CallDevices`, QML singleton, started in `Main.qml`)

Properties: `revision`, `microphonesJson`, `speakersJson`, `camerasJson` (`[{id,name,isDefault}]`),
`microphoneId`, `speakerId`, `cameraId` (the choice, `""` = default), `microphoneMissing`,
`speakerMissing`, `cameraMissing`, `echoCancel`, `noiseSuppress`, `autoGain`, `pushToTalk`,
`pttKey`, `pttKeyCode` (compare with `event.key`), `cameraOffWhenHidden`, `testing`, `level`,
`peak` (0 to 1), `previewRevision`, `remoteRevision`, `microphoneOpen`, `cameraOpen`,
`devicesOpen`, `transmitting`, `real` (false: synthetic devices), `error` (text key or `""`).

Calls: `init()`, `refresh()` (when the settings page opens), `watch(on)` (while it is visible, to
see plugged devices), `setMicrophone(id)`, `setSpeaker(id)`, `setCamera(id)`,
`enableEchoCancel(on)`, `enableNoiseSuppress(on)`, `enableAutoGain(on)`, `enablePushToTalk(on)`,
`choosePttKey(text) -> bool`, `pttKeyName(code) -> text`, `pttPressed(held)`,
`enableCameraOffWhenHidden(on)`, `setWindowHidden(hidden)` (main window),
`setCallWindowHidden(hidden)` (no call window on screen), `testStart(mic, camera)`, `testStop()`,
`previewUrl(rev)`, `videoUrl("local"|"remote", maxWidth, rev)` (a `data:` URL of a picture, `""`
for none). Error texts: `calldev-error-none|failed|locked`.

`--demo` and every test use synthetic devices (a tone of 440 Hz, a moving test pattern); a real run
uses Qt Multimedia. Which one is decided in `main.rs`, never by a setting.

## Not done here

* **Sending the screen**: the capture is built (`docs/screen-sharing.md`: the portal's dialog, the
  notice, closing on lock) but the media engine has no video yet, so no real backend offers it.
* A recording feature, a global push-to-talk key, a speaker test tone.
* Release of the microphone while muted (the microphone stays open for the length of a call).
