#pragma once

// The sound devices of the voice messages (Qt Multimedia): one object plays mono PCM, one
// records it. Both are used on the GUI thread by `bridge/media.rs`; nothing here parses a file
// (the decoder process makes the PCM) and nothing is written to disk.

#include <cstdint>
#include <memory>
#include <vector>

#include "rust/cxx.h"

class QAudioSink;
class QAudioSource;
class QBuffer;
class QIODevice;

class AudioOut {
public:
    AudioOut();
    ~AudioOut();
    // Plays `pcm` (mono, 48 kHz, signed 16 bit) from its beginning. 0 on success, 1 when there
    // is no output device, 2 when it cannot start.
    int start(rust::Slice<const int16_t> pcm);
    void pause();
    void resume();
    void stop();
    uint64_t played_us() const;
    bool finished() const;

private:
    std::unique_ptr<QAudioSink> sink_;
    std::unique_ptr<QBuffer> buffer_;
};

class AudioIn {
public:
    AudioIn();
    ~AudioIn();
    // Opens the microphone. 0 on success, 1 when there is none, 2 when it cannot start.
    int begin();
    // The same with the device of this id ("" is the default), as `call_device_list` names it.
    int begin_device(rust::Str id);
    bool failed() const;
    // What was captured since the last call, as mono signed 16 bit at `rate()`.
    rust::Vec<int16_t> drain();
    int rate() const;
    void end();

private:
    std::unique_ptr<QAudioSource> source_;
    QIODevice* io_ = nullptr;
    int rate_ = 48000;
    int channels_ = 1;
    int format_ = 0;
    // The bytes of a frame that a chunk ended in the middle of: they start the next chunk.
    std::vector<char> pending_;
};

std::unique_ptr<AudioOut> new_audio_out();
std::unique_ptr<AudioIn> new_audio_in();
