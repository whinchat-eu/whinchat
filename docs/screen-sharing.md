# Screen sharing in calls

This page says how the program asks for a screen, what the person always sees while it is
shared, what the program refuses to do, and what is **not** working yet. It belongs to
`docs/device-privacy.md` (the device rules) and `docs/calls-architecture.md` (sections 6 and 7).

## Status in one paragraph

The capture side is built and tested with a fake portal: the request to the desktop portal, the
consent dialog, the stream, the notice that cannot be dismissed, and closing on stop, hang-up, lock
and panic. **The picture is sent**: in a video call the screen's pictures go to the media process,
which encodes them with VP8 (`docs/video-codec.md`) and sends them on the call's video track in
place of the camera (`docs/calls-architecture.md`, section 7). A voice call has no video track,
so it shows no share button. Talk and Matrix offer it (`call_screen_share`). Nothing in this page
was run against a real portal or a real browser on the other side (see "What needs a human
test").

## How a share starts (Wayland)

1. In an **answered** call (state *connected*) the person presses *Share your screen*. A ringing,
   calling or declined call opens nothing.
2. The device host asks the screen capture to open. On a Wayland session Qt Multimedia's screen
   capture (`QScreenCapture`, FFmpeg backend) runs the portal's ScreenCast flow on the session bus
   with `org.freedesktop.portal.Desktop`: `CreateSession`, `SelectSources`, `Start`,
   `OpenPipeWireRemote`, and then reads the PipeWire stream. The desktop shows **its own dialog**:
   a monitor or a window, chosen by the person.
   `QScreenCapture` needs Qt 6.5: a build with an older Qt has no screen capture and says that
   sharing is not supported, as on X11.
3. While that dialog is open the call window says *Choose what to share in the system dialog.
   Nothing is shared yet.* with a *Cancel* button. No picture is read and nothing is sent.
4. When the person has chosen, pictures flow, and only then the row is `sharing`. The banner
   changes to *You are sharing your screen* with *Stop sharing*.

The program never picks a screen, never passes a source, and **keeps no restore token**: the
dialog is shown **every time**, also for the next share in the same call. (The program does not
use the portal's "remember this choice"; the code of Qt 6.12's capture holds no restore token
either. A human test must confirm that the dialog appears on every start.)

## What the person always sees

While the screen is shared, or while the dialog is open:

* The **banner** at the top of the call window, in the big and in the small window. It has no
  close button and no way to be dismissed; it goes away only with the share. The *Stop sharing*
  button is on it, and the share button of the controls stops the share too.
* A **strip** at the top of the main window with the same words and the same stop button.
* The **tray icon's tooltip** says *Whinchat: you are sharing your screen in a call*.
* The desktop's own indicator (the portal's "recording" mark) is the system's, not ours.

The banner is driven by what the screen device reports, never by the request: a request that is
refused or cancelled never shows "sharing".

## What stops a share at once

The portal session is closed, on the Qt thread, as soon as one of these happens:

* *Stop sharing* or *Cancel* (banner, strip or the share button).
* Hang-up (either side), a call that fails or times out.
* The lock and the panic lock (`DeviceHost::lock_down` closes the screen synchronously before the
  lock returns), and ending all calls for privacy.
* The system ends the stream (its own stop button, the shared window closes), or the portal
  breaks. This stops the share only; the call goes on and a note says so.
* A policy that forbids screen sharing (`screen_share`, `docs/enterprise.md`) while a share is
  running.

After a share ended for any reason the program does **not** ask again by itself; the person asks
again, and the dialog appears again.

## What is refused

* **X11 and every other platform than Wayland**: the request is refused with the message *Screen
  sharing needs a Wayland session with the desktop portal. Nothing was shared.* Qt's capture on X11
  grabs the screen directly, without asking; the program does not allow that. (An X11 session with
  a portal could be served by a portal client of our own with PipeWire reading; this is not built.)
* A Wayland session without the portal, or a portal that says no: the capture reports an error
  before any picture; the note says that the dialog was closed or gave no screen.
* A **cancelled dialog**: the call goes on without sharing, with a short note; no error, no
  hang-up.
* A backend or an organisation that does not offer it (`call_screen_share` false, policy
  `screen_share` forbidden): no button, and a command that arrives anyway is ignored.

## Flatpak and permissions

A Flatpak app reaches the portals (`org.freedesktop.portal.Desktop`) without any permission of its
own, and the portal hands the PipeWire connection over as a file descriptor
(`OpenPipeWireRemote`), so the manifest (`packaging/flatpak/eu.whinchat.Whinchat.yml`) needs **no
new line** for screen sharing. Where a sandbox filters the session bus by name (a different
packaging, a policy proxy), the only name this feature needs is:

```
--talk-name=org.freedesktop.portal.Desktop
```

and nothing broader: no `--filesystem`, no `--device=all`, no `--socket=session-bus`, no PipeWire
socket, and **never** a name of a shell's private screen cast interface
(`org.gnome.Shell.Screencast`, `org.kde.KWin.ScreenShot2`): the program must not bypass the portal's
dialog.

## Privacy notes

* No recording, no file, no frame buffer beyond the newest picture; pictures are scaled to at most
  1280×720, converted to I420 and handed to the call. Nothing is saved.
* The picture goes only to the peers of the call through the media path; it adds no host to the
  data sheet. What the other side sees is what the person chose in the dialog.
* The call window title, the notice and the tray text hold no names of the chosen windows.
* Under the lock screen the notice is not shown (the calls are over by then).
* Tests never open a real screen: they use `devices::screen::fake::FakePortal`, a script that is
  told what the person does in the dialog.

## Code map

| Part | Where |
|---|---|
| Trait `ScreenCapture` (`Closed`, `Asking`, `Live`), refusal and cancel errors | `core/devices/mod.rs` |
| `ScreenLink` (the portal connection), `PortalScreen`, `FakePortal` | `core/devices/screen.rs` |
| Qt link (`QScreenCapture`, Wayland check) | `cpp/call_devices.cpp` (`ScreenIn`), `bridge/devices.rs` (`QtScreenLink`) |
| Rows follow the device: `sharing`, `sharingAsking`, `screenNote` | `core/hub/calls/share.rs`, `core/callsjson.rs` |
| Banner, strip, notes | `qml/CallWindow.qml`, `qml/SharingStrip.qml` (in `Main.qml`) |
| Tests | `core/devices/screen.rs`, `core/tests/screen.rs`, `qml/tests/tst_calls*.qml` |

## How the picture goes out, and what is not built

* The device host hands the media process a screen picture every 40 ms while the share is live
  (`Track::Screen`). The engine encodes it at up to 1920 × 1080 (the capture is scaled to 1280 ×
  720 today), at most 30 a second, and sends it on the video track; the camera waits while
  screen pictures come and takes the track back one second after the last. *Stop* closes the
  portal session at once, so no picture is read after it; what the send queue still held goes
  out (at most about half a second at a low rate, measured in
  `the_shared_screen_takes_the_track_and_stops_at_once`).
* The screen shares the camera's track: the other side sees the screen where our camera was.
  Talk's web client has a separate "screen" connection, Element a second video section after
  `m.call.negotiate`; neither is built. The screen of the other side arrives the same way, as
  the picture of the call.
* **X11**: optional portal client of our own (CreateSession, SelectSources with no restore token,
  Start, OpenPipeWireRemote through `ashpd`, which the program already depends on for the secret
  portal) and a PipeWire reader; this adds `libpipewire` as a build requirement, so it was not
  done here.

## What needs a human test (real Wayland session)

* The portal dialog appears with `QScreenCapture` on a real compositor (GNOME, KDE, wlroots) and
  names the program properly.
* A choice shows pictures; *Cancel* in the dialog ends in the note, not in an error; no second
  dialog appears by itself.
* *Stop sharing* removes the compositor's recording indicator within a moment.
* Closing the shared window, or the compositor's own stop button, ends the share and shows the note.
* Lock and panic remove the indicator at once.
* Behaviour with a missing portal backend (a bare compositor).
