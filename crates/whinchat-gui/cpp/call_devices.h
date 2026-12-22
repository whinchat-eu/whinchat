#pragma once

// The devices of voice and video calls (Qt Multimedia): the list of microphones, speakers and
// cameras, a speaker that takes live sound, and a camera. The microphone is `AudioIn` of
// `audio_io.h` (started with a device id). Everything here is used on the Qt thread by
// `bridge/devices.rs`, only for a call that was answered or for the settings test, and is
// closed (`end`) when the call ends, on lock and on panic. Nothing here records, nothing is
// written to disk, and the conversions (resampling, I420, framing) are in Rust, where they are
// tested; this file only moves buffers.

#include <cstdint>
#include <memory>

#include <QtCore/QtGlobal>

#include "rust/cxx.h"

// QScreenCapture came with Qt 6.5. With an older Qt (Ubuntu 24.04 ships 6.4) the program builds
// without it: `screen_share_supported()` says no and `ScreenIn` never starts.
#define WHINCHAT_SCREEN_CAPTURE (QT_VERSION >= QT_VERSION_CHECK(6, 5, 0))

class QAudioSink;
class QCamera;
class QScreenCapture;
class QImage;
class QIODevice;
class QMediaCaptureSession;
class QVideoSink;

// The devices of a kind (0 microphone, 1 speaker, 2 camera), one entry each:
// "<id>\t<name>\t<1 if default else 0>". The id is the system's own id, percent-encoded, so that
// it holds only A-Z a-z 0-9 % . _ ~ -; the name has no control characters.
rust::Vec<rust::String> call_device_list(int kind);

// Grows when a device was plugged in or out (QMediaDevices signals). The first call starts the
// watching.
uint64_t call_device_revision();

// A speaker that takes sound as it comes.
class AudioLive {
public:
    AudioLive();
    ~AudioLive();
    // Opens the output with this id ("" is the default). 0 on success, 1 when there is none,
    // 2 when it cannot start. The format is 48 kHz mono when the device has it, else what it
    // prefers (16 bit): `rate()` and `channels()` say which; the caller converts.
    int begin(rust::Str id);
    // Plays interleaved samples; returns how many were taken (the rest does not fit now).
    uint64_t write(rust::Slice<const int16_t> pcm);
    int rate() const;
    int channels() const;
    bool failed() const;
    void end();

private:
    std::unique_ptr<QAudioSink> sink_;
    QIODevice* io_ = nullptr;
    int rate_ = 48000;
    int channels_ = 1;
};

// A camera: the newest picture as RGBA, at most 1280x720.
class CamIn {
public:
    CamIn();
    ~CamIn();
    // Opens the camera with this id ("" is the default). 0 on success, 1 when there is none,
    // 2 when it cannot start.
    int begin(rust::Str id);
    // Takes the newest picture, if there is a new one since the last call.
    bool take();
    int width() const;
    int height() const;
    // The bytes of the picture taken last (RGBA), `stride()` bytes per row.
    rust::Slice<const uint8_t> rgba() const;
    int stride() const;
    bool failed() const;
    void end();

private:
    std::unique_ptr<QCamera> camera_;
    std::unique_ptr<QMediaCaptureSession> session_;
    std::unique_ptr<QVideoSink> sink_;
    std::unique_ptr<QImage> latest_;
    std::unique_ptr<QImage> taken_;
    bool fresh_ = false;
    bool failed_ = false;
};

// Whether a screen can be shared here at all: only in a Wayland session, where Qt asks the
// desktop's portal (xdg-desktop-portal ScreenCast, PipeWire) and the portal asks the person.
// Any other platform (X11: Qt would read the whole root window unasked; offscreen) says no.
bool screen_share_supported();

// A shared screen: starting it makes the portal show its own dialog, in which the person picks a
// monitor or a window every time (no choice is remembered); pictures come only after that. The
// newest picture as RGBA, at most 1280x720 (bigger ones are scaled down).
class ScreenIn {
public:
    ScreenIn();
    ~ScreenIn();
    // Starts the request. 0 asked, 1 not supported here (nothing was started), 2 cannot start.
    int begin();
    // 0 the dialog is open, 1 pictures flow, 2 the request ended before any picture (the dialog
    // was closed or the portal said no), 3 the stream broke or ended after pictures flowed.
    int state() const;
    bool take();
    int width() const;
    int height() const;
    rust::Slice<const uint8_t> rgba() const;
    int stride() const;
    // Stops the capture and the portal session at once.
    void end();

private:
#if WHINCHAT_SCREEN_CAPTURE
    std::unique_ptr<QScreenCapture> capture_;
#endif
    std::unique_ptr<QMediaCaptureSession> session_;
    std::unique_ptr<QVideoSink> sink_;
    std::unique_ptr<QImage> latest_;
    std::unique_ptr<QImage> taken_;
    bool fresh_ = false;
    int state_ = 0;
};

std::unique_ptr<ScreenIn> new_screen_in();
std::unique_ptr<AudioLive> new_audio_live();
std::unique_ptr<CamIn> new_cam_in();
