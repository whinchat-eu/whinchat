#include "audio_io.h"

#include <QtCore/QBuffer>
#include <QtCore/QByteArray>
#include <QtCore/QString>
#include <QtMultimedia/QAudioDevice>
#include <QtMultimedia/QAudioFormat>
#include <QtMultimedia/QAudioSink>
#include <QtMultimedia/QAudioSource>
#include <QtMultimedia/QMediaDevices>

#include <algorithm>
#include <cstddef>
#include <cstring>
#include <string>

namespace {
constexpr int kRate = 48000;
}

AudioOut::AudioOut() = default;

AudioOut::~AudioOut()
{
    stop();
}

int AudioOut::start(rust::Slice<const int16_t> pcm)
{
    stop();
    const QAudioDevice device = QMediaDevices::defaultAudioOutput();
    if (device.isNull()) {
        return 1;
    }
    QAudioFormat format;
    format.setSampleRate(kRate);
    format.setChannelCount(1);
    format.setSampleFormat(QAudioFormat::Int16);
    if (!device.isFormatSupported(format)) {
        return 2;
    }
    buffer_ = std::make_unique<QBuffer>();
    buffer_->setData(QByteArray(reinterpret_cast<const char*>(pcm.data()),
                                static_cast<qsizetype>(pcm.size() * sizeof(int16_t))));
    if (!buffer_->open(QIODevice::ReadOnly)) {
        buffer_.reset();
        return 2;
    }
    sink_ = std::make_unique<QAudioSink>(device, format);
    sink_->start(buffer_.get());
    if (sink_->error() != QAudio::NoError) {
        stop();
        return 2;
    }
    return 0;
}

void AudioOut::pause()
{
    if (sink_) {
        sink_->suspend();
    }
}

void AudioOut::resume()
{
    if (sink_) {
        sink_->resume();
    }
}

void AudioOut::stop()
{
    if (sink_) {
        sink_->stop();
        sink_.reset();
    }
    buffer_.reset();
}

uint64_t AudioOut::played_us() const
{
    return sink_ ? static_cast<uint64_t>(sink_->processedUSecs()) : 0;
}

bool AudioOut::finished() const
{
    if (!sink_ || !buffer_) {
        return true;
    }
    // At the end of the buffer the sink goes idle; an error ends it too.
    if (sink_->error() != QAudio::NoError) {
        return true;
    }
    return buffer_->atEnd() && sink_->state() == QAudio::IdleState;
}

AudioIn::AudioIn() = default;

AudioIn::~AudioIn()
{
    end();
}

int AudioIn::begin()
{
    return begin_device(rust::Str());
}

bool AudioIn::failed() const
{
    return source_ && source_->error() != QAudio::NoError;
}

int AudioIn::begin_device(rust::Str id)
{
    end();
    QAudioDevice device = QMediaDevices::defaultAudioInput();
    if (id.size() != 0) {
        device = QAudioDevice();
        const std::string wanted(id.data(), id.size());
        for (const QAudioDevice& d : QMediaDevices::audioInputs()) {
            if (QString::fromLatin1(d.id().toPercentEncoding()).toStdString() == wanted) {
                device = d;
                break;
            }
        }
    }
    if (device.isNull()) {
        return 1;
    }
    QAudioFormat format;
    format.setSampleRate(kRate);
    format.setChannelCount(1);
    format.setSampleFormat(QAudioFormat::Int16);
    if (!device.isFormatSupported(format)) {
        format = device.preferredFormat();
    }
    switch (format.sampleFormat()) {
    case QAudioFormat::UInt8:
    case QAudioFormat::Int16:
    case QAudioFormat::Int32:
    case QAudioFormat::Float:
        break;
    default:
        return 2;
    }
    rate_ = format.sampleRate();
    channels_ = std::max(1, format.channelCount());
    format_ = static_cast<int>(format.sampleFormat());
    source_ = std::make_unique<QAudioSource>(device, format);
    io_ = source_->start();
    if (io_ == nullptr || source_->error() != QAudio::NoError) {
        end();
        return 2;
    }
    return 0;
}

rust::Vec<int16_t> AudioIn::drain()
{
    rust::Vec<int16_t> out;
    if (io_ == nullptr) {
        return out;
    }
    const QByteArray chunk = io_->readAll();
    const auto sampleFormat = static_cast<QAudioFormat::SampleFormat>(format_);
    const int width = sampleFormat == QAudioFormat::UInt8 ? 1
        : sampleFormat == QAudioFormat::Int16             ? 2
                                                           : 4;
    const qsizetype frame = static_cast<qsizetype>(width) * channels_;
    // A chunk need not end on a frame border: the rest waits for the next chunk, so that no
    // sample is lost and the following ones stay aligned.
    pending_.insert(pending_.end(), chunk.constData(), chunk.constData() + chunk.size());
    const qsizetype frames = static_cast<qsizetype>(pending_.size()) / frame;
    const char* p = pending_.data();
    for (qsizetype i = 0; i < frames; ++i) {
        double sum = 0.0;
        for (int c = 0; c < channels_; ++c) {
            const char* s = p + i * frame + c * width;
            double v = 0.0;
            switch (sampleFormat) {
            case QAudioFormat::UInt8:
                v = (static_cast<double>(static_cast<uint8_t>(*s)) - 128.0) * 256.0;
                break;
            case QAudioFormat::Int16: {
                int16_t x;
                std::memcpy(&x, s, sizeof x);
                v = x;
                break;
            }
            case QAudioFormat::Int32: {
                int32_t x;
                std::memcpy(&x, s, sizeof x);
                v = static_cast<double>(x) / 65536.0;
                break;
            }
            default: {
                float x;
                std::memcpy(&x, s, sizeof x);
                v = static_cast<double>(x) * 32767.0;
                break;
            }
            }
            sum += v;
        }
        const double mean = std::clamp(sum / channels_, -32768.0, 32767.0);
        out.push_back(static_cast<int16_t>(mean));
    }
    pending_.erase(pending_.begin(), pending_.begin() + static_cast<std::ptrdiff_t>(frames * frame));
    return out;
}

int AudioIn::rate() const
{
    return rate_;
}

void AudioIn::end()
{
    if (source_) {
        source_->stop();
        source_.reset();
    }
    io_ = nullptr;
    pending_.clear();
}

std::unique_ptr<AudioOut> new_audio_out()
{
    return std::make_unique<AudioOut>();
}

std::unique_ptr<AudioIn> new_audio_in()
{
    return std::make_unique<AudioIn>();
}
