#include "call_devices.h"

#include <QtCore/QByteArray>
#include <QtCore/QObject>
#include <QtCore/QString>
#include <QtGui/QGuiApplication>
#include <QtGui/QImage>
#include <QtMultimedia/QAudioDevice>
#include <QtMultimedia/QAudioFormat>
#include <QtMultimedia/QAudioSink>
#include <QtMultimedia/QCamera>
#include <QtMultimedia/QCameraDevice>
#include <QtMultimedia/QCameraFormat>
#include <QtMultimedia/QMediaCaptureSession>
#include <QtMultimedia/QMediaDevices>
#if WHINCHAT_SCREEN_CAPTURE
#include <QtMultimedia/QScreenCapture>
#endif
#include <QtMultimedia/QVideoFrame>
#include <QtMultimedia/QVideoSink>

#include <algorithm>
#include <atomic>
#include <cstring>
#include <string>

namespace {
constexpr int kRate = 48000;
constexpr int kMaxWidth = 1280;
constexpr int kMaxHeight = 720;

std::atomic<uint64_t> g_revision { 1 };

// The id as it goes through Rust: percent-encoded, so only plain characters remain.
std::string encodeId(const QByteArray& id)
{
    return QString::fromLatin1(id.toPercentEncoding()).toStdString();
}

// A name for a list: no control characters, not too long.
std::string cleanName(const QString& name)
{
    QString out;
    for (const QChar c : name.left(120)) {
        out.append(c.isPrint() ? c : QChar(u' '));
    }
    return out.toStdString();
}

bool sameId(const QByteArray& id, const rust::Str& wanted)
{
    return encodeId(id) == std::string(wanted.data(), wanted.size());
}

QAudioDevice findOutput(const rust::Str& id)
{
    if (id.size() == 0) {
        return QMediaDevices::defaultAudioOutput();
    }
    for (const QAudioDevice& d : QMediaDevices::audioOutputs()) {
        if (sameId(d.id(), id)) {
            return d;
        }
    }
    return QAudioDevice();
}

QCameraDevice findCamera(const rust::Str& id)
{
    if (id.size() == 0) {
        return QMediaDevices::defaultVideoInput();
    }
    for (const QCameraDevice& d : QMediaDevices::videoInputs()) {
        if (sameId(d.id(), id)) {
            return d;
        }
    }
    return QCameraDevice();
}
} // namespace

rust::Vec<rust::String> call_device_list(int kind)
{
    rust::Vec<rust::String> out;
    auto add = [&out](const QByteArray& id, const QString& name, bool isDefault) {
        if (out.size() >= 64) {
            return;
        }
        std::string line = encodeId(id) + "\t" + cleanName(name) + "\t" + (isDefault ? "1" : "0");
        out.push_back(rust::String(line));
    };
    if (kind == 0) {
        const QByteArray def = QMediaDevices::defaultAudioInput().id();
        for (const QAudioDevice& d : QMediaDevices::audioInputs()) {
            add(d.id(), d.description(), d.id() == def);
        }
    } else if (kind == 1) {
        const QByteArray def = QMediaDevices::defaultAudioOutput().id();
        for (const QAudioDevice& d : QMediaDevices::audioOutputs()) {
            add(d.id(), d.description(), d.id() == def);
        }
    } else {
        const QByteArray def = QMediaDevices::defaultVideoInput().id();
        for (const QCameraDevice& d : QMediaDevices::videoInputs()) {
            add(d.id(), d.description(), d.id() == def);
        }
    }
    return out;
}

uint64_t call_device_revision()
{
    // Created on first use, in the thread that has the event loop; it lives as long as the program.
    static QMediaDevices* watcher = [] {
        auto* w = new QMediaDevices();
        auto bump = [] { g_revision.fetch_add(1); };
        QObject::connect(w, &QMediaDevices::audioInputsChanged, w, bump);
        QObject::connect(w, &QMediaDevices::audioOutputsChanged, w, bump);
        QObject::connect(w, &QMediaDevices::videoInputsChanged, w, bump);
        return w;
    }();
    (void)watcher;
    return g_revision.load();
}

AudioLive::AudioLive() = default;

AudioLive::~AudioLive()
{
    end();
}

int AudioLive::begin(rust::Str id)
{
    end();
    const QAudioDevice device = findOutput(id);
    if (device.isNull()) {
        return 1;
    }
    QAudioFormat format;
    format.setSampleRate(kRate);
    format.setChannelCount(1);
    format.setSampleFormat(QAudioFormat::Int16);
    if (!device.isFormatSupported(format)) {
        format = device.preferredFormat();
        format.setSampleFormat(QAudioFormat::Int16);
        if (!device.isFormatSupported(format)) {
            return 2;
        }
    }
    rate_ = format.sampleRate();
    channels_ = std::max(1, format.channelCount());
    sink_ = std::make_unique<QAudioSink>(device, format);
    // About 100 ms of sound in the device: enough for the network's jitter, short enough that
    // the echo canceller's reference stays close to what is heard.
    sink_->setBufferSize(static_cast<qsizetype>(rate_) * channels_ * 2 / 10);
    io_ = sink_->start();
    if (io_ == nullptr || sink_->error() != QAudio::NoError) {
        end();
        return 2;
    }
    return 0;
}

uint64_t AudioLive::write(rust::Slice<const int16_t> pcm)
{
    if (io_ == nullptr || !sink_) {
        return 0;
    }
    const qint64 room = sink_->bytesFree();
    const qint64 want = static_cast<qint64>(pcm.size() * sizeof(int16_t));
    const qint64 n = std::min(room, want);
    const qint64 aligned = n - (n % (2 * channels_));
    if (aligned <= 0) {
        return 0;
    }
    const qint64 wrote = io_->write(reinterpret_cast<const char*>(pcm.data()), aligned);
    return wrote > 0 ? static_cast<uint64_t>(wrote / 2) : 0;
}

int AudioLive::rate() const
{
    return rate_;
}

int AudioLive::channels() const
{
    return channels_;
}

bool AudioLive::failed() const
{
    return sink_ && sink_->error() != QAudio::NoError;
}

void AudioLive::end()
{
    if (sink_) {
        sink_->stop();
        sink_.reset();
    }
    io_ = nullptr;
}

CamIn::CamIn() = default;

CamIn::~CamIn()
{
    end();
}

int CamIn::begin(rust::Str id)
{
    end();
    const QCameraDevice device = findCamera(id);
    if (device.isNull()) {
        return 1;
    }
    camera_ = std::make_unique<QCamera>(device);
    // The format closest to 1280x720 without going above it, and the most pictures a second.
    QCameraFormat best;
    for (const QCameraFormat& f : device.videoFormats()) {
        const QSize s = f.resolution();
        if (s.width() > kMaxWidth || s.height() > kMaxHeight || f.maxFrameRate() < 15) {
            continue;
        }
        if (best.isNull() || s.width() * s.height() > best.resolution().width() * best.resolution().height()
            || (s == best.resolution() && f.maxFrameRate() > best.maxFrameRate())) {
            best = f;
        }
    }
    if (!best.isNull()) {
        camera_->setCameraFormat(best);
    }
    session_ = std::make_unique<QMediaCaptureSession>();
    sink_ = std::make_unique<QVideoSink>();
    latest_ = std::make_unique<QImage>();
    taken_ = std::make_unique<QImage>();
    session_->setCamera(camera_.get());
    session_->setVideoSink(sink_.get());
    QObject::connect(sink_.get(), &QVideoSink::videoFrameChanged, sink_.get(), [this](const QVideoFrame& frame) {
        QImage img = frame.toImage();
        if (img.isNull()) {
            return;
        }
        if (img.width() > kMaxWidth || img.height() > kMaxHeight) {
            img = img.scaled(kMaxWidth, kMaxHeight, Qt::KeepAspectRatio, Qt::FastTransformation);
        }
        *latest_ = img.convertToFormat(QImage::Format_RGBA8888);
        fresh_ = true;
    });
    QObject::connect(camera_.get(), &QCamera::errorOccurred, camera_.get(),
        [this](QCamera::Error, const QString&) { failed_ = true; });
    failed_ = false;
    camera_->start();
    if (failed_) {
        end();
        return 2;
    }
    return 0;
}

bool CamIn::take()
{
    if (!fresh_ || !latest_) {
        return false;
    }
    std::swap(latest_, taken_);
    fresh_ = false;
    return !taken_->isNull();
}

int CamIn::width() const
{
    return taken_ ? taken_->width() : 0;
}

int CamIn::height() const
{
    return taken_ ? taken_->height() : 0;
}

rust::Slice<const uint8_t> CamIn::rgba() const
{
    // The picture stays until the next `take` or `end`; the caller converts it at once.
    if (!taken_ || taken_->isNull()) {
        return rust::Slice<const uint8_t>();
    }
    return rust::Slice<const uint8_t>(taken_->constBits(), static_cast<size_t>(taken_->sizeInBytes()));
}

int CamIn::stride() const
{
    return taken_ ? static_cast<int>(taken_->bytesPerLine()) : 0;
}

bool CamIn::failed() const
{
    return failed_;
}

void CamIn::end()
{
    if (camera_) {
        camera_->stop();
    }
    if (session_) {
        session_->setCamera(nullptr);
        session_->setVideoSink(nullptr);
    }
    sink_.reset();
    session_.reset();
    camera_.reset();
    latest_.reset();
    taken_.reset();
    fresh_ = false;
}

bool screen_share_supported()
{
#if WHINCHAT_SCREEN_CAPTURE
    return QGuiApplication::platformName().startsWith(QStringLiteral("wayland"));
#else
    return false;
#endif
}

ScreenIn::ScreenIn() = default;

ScreenIn::~ScreenIn()
{
    end();
}

int ScreenIn::begin()
{
    end();
#if WHINCHAT_SCREEN_CAPTURE
    if (!screen_share_supported()) {
        return 1;
    }
    capture_ = std::make_unique<QScreenCapture>();
    session_ = std::make_unique<QMediaCaptureSession>();
    sink_ = std::make_unique<QVideoSink>();
    latest_ = std::make_unique<QImage>();
    taken_ = std::make_unique<QImage>();
    session_->setScreenCapture(capture_.get());
    session_->setVideoSink(sink_.get());
    state_ = 0;
    QObject::connect(sink_.get(), &QVideoSink::videoFrameChanged, sink_.get(), [this](const QVideoFrame& frame) {
        QImage img = frame.toImage();
        if (img.isNull()) {
            return;
        }
        if (img.width() > kMaxWidth || img.height() > kMaxHeight) {
            img = img.scaled(kMaxWidth, kMaxHeight, Qt::KeepAspectRatio, Qt::SmoothTransformation);
        }
        *latest_ = img.convertToFormat(QImage::Format_RGBA8888);
        fresh_ = true;
        // The first picture is the proof that the person chose something.
        if (state_ == 0) {
            state_ = 1;
        }
    });
    QObject::connect(capture_.get(), &QScreenCapture::errorOccurred, capture_.get(),
        [this](QScreenCapture::Error, const QString&) { state_ = state_ == 1 ? 3 : 2; });
    QObject::connect(capture_.get(), &QScreenCapture::activeChanged, capture_.get(), [this](bool active) {
        if (!active && state_ == 1) {
            state_ = 3;
        }
    });
    // The portal's dialog opens now; nothing is captured before the person has chosen.
    capture_->start();
    return 0;
#else
    return 1;
#endif
}

int ScreenIn::state() const
{
    return state_;
}

bool ScreenIn::take()
{
    if (!fresh_ || !latest_ || state_ != 1) {
        return false;
    }
    std::swap(latest_, taken_);
    fresh_ = false;
    return !taken_->isNull();
}

int ScreenIn::width() const
{
    return taken_ ? taken_->width() : 0;
}

int ScreenIn::height() const
{
    return taken_ ? taken_->height() : 0;
}

rust::Slice<const uint8_t> ScreenIn::rgba() const
{
    if (!taken_ || taken_->isNull()) {
        return rust::Slice<const uint8_t>();
    }
    return rust::Slice<const uint8_t>(taken_->constBits(), static_cast<size_t>(taken_->sizeInBytes()));
}

int ScreenIn::stride() const
{
    return taken_ ? static_cast<int>(taken_->bytesPerLine()) : 0;
}

void ScreenIn::end()
{
#if WHINCHAT_SCREEN_CAPTURE
    if (capture_) {
        capture_->stop();
    }
    if (session_) {
        session_->setScreenCapture(nullptr);
        session_->setVideoSink(nullptr);
    }
#endif
    sink_.reset();
    session_.reset();
#if WHINCHAT_SCREEN_CAPTURE
    capture_.reset();
#endif
    latest_.reset();
    taken_.reset();
    fresh_ = false;
    state_ = 0;
}

std::unique_ptr<ScreenIn> new_screen_in()
{
    return std::make_unique<ScreenIn>();
}

std::unique_ptr<AudioLive> new_audio_live()
{
    return std::make_unique<AudioLive>();
}

std::unique_ptr<CamIn> new_cam_in()
{
    return std::make_unique<CamIn>();
}
