// Injected into every page of the interop browser before the page's own scripts run (see
// scripts/interop/browser.py). Two jobs, both for the test only:
//
// 1. Addresses. The browser runs in a network namespace of its own that reaches the host's
//    loopback only through forwarded ports (scripts/interop/run-browser.sh), so its media go
//    through the local coturn: the connection is forced to relay candidates. The test servers name
//    coturn 192.0.2.10 (TEST-NET-1, see FAKE_IP in
//    crates/whinchat-gui/src/core/tests/e2e_calls.rs), which is 127.0.0.1 here: the ICE servers and
//    what the page is told say 127.0.0.1 where the server or the peer wrote 192.0.2.10. Only
//    relay candidates are signalled. Nothing else in the SDP changes.
// 2. Measuring. Every peer connection is kept in window.__pcs; window.__measure(seconds) returns
//    what getStats() counted in that window and how much of the received sound is the 440 Hz tone
//    (an AnalyserNode on each received audio track).
(() => {
  const FAKE = '192.0.2.10';
  const REAL = '127.0.0.1';
  const inn = (s) => (typeof s === 'string' ? s.split(FAKE).join(REAL) : s);
  const relayed = (c) => / typ relay( |$)/.test(c);
  // An SDP of the page with its relay candidates only.
  const outSdp = (sdp) =>
    sdp
      .split('\r\n')
      .filter((l) => !l.startsWith('a=candidate:') || relayed(l))
      .join('\r\n');
  const Native = window.RTCPeerConnection;
  window.__pcs = [];
  window.__ears = [];

  const servers = (cfg) => {
    cfg = { ...(cfg || {}), iceTransportPolicy: 'relay' };
    if (Array.isArray(cfg.iceServers)) {
      cfg.iceServers = cfg.iceServers.map((s) => {
        const urls = s.urls === undefined ? s.url : s.urls;
        return { ...s, urls: Array.isArray(urls) ? urls.map(inn) : inn(urls) };
      });
    }
    return cfg;
  };

  const ear = (track) => {
    try {
      const ctx = new AudioContext();
      const src = ctx.createMediaStreamSource(new MediaStream([track]));
      const an = ctx.createAnalyser();
      an.fftSize = 32768;
      src.connect(an);
      window.__ears.push({ ctx, an, track });
    } catch (e) {
      window.__earError = String(e);
    }
  };

  const wrapEvent = (pc, e) => {
    if (!e.candidate || !e.candidate.candidate) return e;
    const c = e.candidate;
    if (!relayed(c.candidate)) return null;
    const cand = new RTCIceCandidate({
      candidate: c.candidate,
      sdpMid: c.sdpMid,
      sdpMLineIndex: c.sdpMLineIndex,
      usernameFragment: c.usernameFragment,
    });
    return { type: e.type, candidate: cand, target: pc, currentTarget: pc };
  };
  // setConfiguration must not lift the relay policy either.
  const nativeSet = Native.prototype.setConfiguration;

  class PC extends Native {
    constructor(cfg, ...rest) {
      const used = servers(cfg);
      super(used, ...rest);
      window.__pcs.push(this);
      this.__servers = (used.iceServers || []).map((x) => [].concat(x.urls).join(' ')).join(', ');
      this.__errors = [];
      super.addEventListener('icecandidateerror', (e) => {
        if (this.__errors.length < 20) this.__errors.push(`${e.errorCode} ${e.errorText} ${e.url}`);
      });
      super.addEventListener('track', (e) => {
        if (e.track && e.track.kind === 'audio') ear(e.track);
      });
      this.__oic = null;
      super.addEventListener('icecandidate', (e) => {
        if (!this.__oic) return;
        const w = wrapEvent(this, e);
        if (w) this.__oic.call(this, w);
      });
    }
    setConfiguration(cfg) { return nativeSet.call(this, servers(cfg)); }
    set onicecandidate(h) { this.__oic = h; }
    get onicecandidate() { return this.__oic; }
    addEventListener(type, h, opts) {
      if (type !== 'icecandidate' || typeof h !== 'function') return super.addEventListener(type, h, opts);
      // shortcut: removeEventListener of such a listener does nothing; the pages tested close the connection instead.
      return super.addEventListener(type, (e) => {
        const w = wrapEvent(this, e);
        if (w) h.call(this, w);
      }, opts);
    }
    get localDescription() {
      const d = super.localDescription;
      return d && new RTCSessionDescription({ type: d.type, sdp: outSdp(d.sdp) });
    }
    get currentLocalDescription() {
      const d = super.currentLocalDescription;
      return d && new RTCSessionDescription({ type: d.type, sdp: outSdp(d.sdp) });
    }
    get pendingLocalDescription() {
      const d = super.pendingLocalDescription;
      return d && new RTCSessionDescription({ type: d.type, sdp: outSdp(d.sdp) });
    }
    setRemoteDescription(d, ...rest) {
      if (d && d.sdp) d = { type: d.type, sdp: inn(d.sdp) };
      return super.setRemoteDescription(d, ...rest);
    }
    addIceCandidate(c, ...rest) {
      if (c && c.candidate) {
        c = new RTCIceCandidate({
          candidate: inn(c.candidate),
          sdpMid: c.sdpMid,
          sdpMLineIndex: c.sdpMLineIndex,
          usernameFragment: c.usernameFragment,
        });
      }
      return super.addIceCandidate(c, ...rest);
    }
  }
  window.RTCPeerConnection = PC;
  window.webkitRTCPeerConnection = PC;

  const stats = async () => {
    const all = [];
    for (const pc of window.__pcs) {
      if (pc.connectionState === 'closed') continue;
      const r = await pc.getStats();
      const byId = {};
      r.forEach((s) => { byId[s.id] = s; });
      all.push({ state: pc.connectionState, ice: pc.iceConnectionState, byId });
    }
    return all;
  };

  // Share of the energy that is the 440 Hz tone (1 is a pure tone), and the RMS level (0..1).
  const listen = (an, rate) => {
    const x = new Float32Array(an.fftSize);
    an.getFloatTimeDomainData(x);
    const w = (2 * Math.PI * 440) / rate;
    let re = 0, im = 0, energy = 0;
    for (let i = 0; i < x.length; i++) {
      re += x[i] * Math.cos(w * i);
      im += x[i] * Math.sin(w * i);
      energy += x[i] * x[i];
    }
    return {
      tone: energy > 0 ? (2 * (re * re + im * im)) / (x.length * energy) : 0,
      rms: Math.sqrt(energy / x.length),
    };
  };

  const sum = (snap, kind, type, field) => {
    let n = 0;
    for (const pc of snap) {
      for (const s of Object.values(pc.byId)) {
        if (s.type === type && s.kind === kind && typeof s[field] === 'number') n += s[field];
      }
    }
    return n;
  };
  const codecs = (snap, type) => {
    const found = new Set();
    for (const pc of snap) {
      for (const s of Object.values(pc.byId)) {
        if (s.type === type && s.codecId && pc.byId[s.codecId]) found.add(pc.byId[s.codecId].mimeType);
      }
    }
    return [...found];
  };
  const route = (snap) => {
    for (const pc of snap) {
      for (const s of Object.values(pc.byId)) {
        if (s.type === 'transport' && s.selectedCandidatePairId && pc.byId[s.selectedCandidatePairId]) {
          const p = pc.byId[s.selectedCandidatePairId];
          const l = pc.byId[p.localCandidateId] || {};
          const r = pc.byId[p.remoteCandidateId] || {};
          return { local: `${l.address}:${l.port} ${l.candidateType}`, remote: `${r.address}:${r.port} ${r.candidateType}` };
        }
      }
    }
    return null;
  };

  window.__measure = async (secs) => {
    const a = await stats();
    const heard = [];
    const end = performance.now() + secs * 1000;
    while (performance.now() < end) {
      await new Promise((r) => setTimeout(r, 500));
      for (const e of window.__ears) {
        if (e.ctx.state === 'suspended') await e.ctx.resume();
        if (e.track.readyState === 'live') heard.push(listen(e.an, e.ctx.sampleRate));
      }
    }
    const b = await stats();
    const d = (kind, type, field) => sum(b, kind, type, field) - sum(a, kind, type, field);
    const energy = d('audio', 'inbound-rtp', 'totalAudioEnergy');
    const duration = d('audio', 'inbound-rtp', 'totalSamplesDuration');
    const mean = (k) => (heard.length ? heard.reduce((s, h) => s + h[k], 0) / heard.length : 0);
    const raw = {};
    for (const pc of b) {
      for (const x of Object.values(pc.byId)) {
        if (x.type === 'inbound-rtp' && x.kind === 'audio') {
          for (const k of ['ssrc', 'mid', 'trackIdentifier', 'totalSamplesReceived', 'concealedSamples', 'silentConcealedSamples',
            'concealmentEvents', 'packetsDiscarded', 'packetsLost', 'jitterBufferEmittedCount', 'insertedSamplesForDeceleration',
            'removedSamplesForAcceleration', 'audioLevel', 'decoderImplementation', 'playoutId', 'jitter']) raw[k] = x[k];
        }
      }
    }
    return {
      audio_in_stats: raw,
      connections: b.map((p) => `${p.state}/${p.ice}`),
      route: route(b),
      audio_in: {
        bytes: d('audio', 'inbound-rtp', 'bytesReceived'),
        packets: d('audio', 'inbound-rtp', 'packetsReceived'),
        level: duration > 0 ? Math.sqrt(energy / duration) : 0,
        codecs: codecs(b, 'inbound-rtp').filter((c) => c.startsWith('audio/')),
      },
      audio_out: {
        bytes: d('audio', 'outbound-rtp', 'bytesSent'),
        level: (() => {
          const e = d('audio', 'media-source', 'totalAudioEnergy');
          const t = d('audio', 'media-source', 'totalSamplesDuration');
          return t > 0 ? Math.sqrt(e / t) : 0;
        })(),
      },
      video_in: {
        bytes: d('video', 'inbound-rtp', 'bytesReceived'),
        frames_decoded: d('video', 'inbound-rtp', 'framesDecoded'),
        frames_decoded_total: sum(b, 'video', 'inbound-rtp', 'framesDecoded'),
        width: sum(b, 'video', 'inbound-rtp', 'frameWidth'),
        height: sum(b, 'video', 'inbound-rtp', 'frameHeight'),
        codecs: codecs(b, 'inbound-rtp').filter((c) => c.startsWith('video/')),
      },
      video_out: {
        bytes: d('video', 'outbound-rtp', 'bytesSent'),
        frames_encoded: d('video', 'outbound-rtp', 'framesEncoded'),
        codecs: codecs(b, 'outbound-rtp').filter((c) => c.startsWith('video/')),
      },
      analyser: { tone: mean('tone'), rms: mean('rms'), samples: heard.length, ears: window.__ears.length, error: window.__earError || null },
    };
  };

  // The candidates and pairs of every connection, for the report of a failed test.
  window.__diag = async () => {
    const lines = [];
    for (const pc of window.__pcs) {
      lines.push(`pc ${pc.connectionState}/${pc.iceConnectionState}/${pc.iceGatheringState}/${pc.signalingState} servers ${pc.__servers}`);
      for (const e of pc.__errors) lines.push(`candidate error ${e}`);
      (await pc.getStats()).forEach((s) => {
        if (s.type === 'local-candidate' || s.type === 'remote-candidate') {
          lines.push(`${s.type} ${s.candidateType} ${s.protocol} ${s.address}:${s.port} ${s.relayProtocol || ''} ${s.url || ''}`);
        } else if (s.type === 'candidate-pair') {
          lines.push(`pair ${s.state} nominated=${s.nominated} sent=${s.requestsSent} recv=${s.responsesReceived} reqrecv=${s.requestsReceived}`);
        }
      });
    }
    return lines.join('\n');
  };

  // Whether a call is up: a connection whose ICE is connected and that receives audio.
  window.__connected = async () => {
    const s = await stats();
    return s.some((p) => (p.ice === 'connected' || p.ice === 'completed')) && sum(s, 'audio', 'inbound-rtp', 'packetsReceived') > 0;
  };
  // Whether every connection the page made is over (closed or failed), and there was one.
  window.__over = () =>
    window.__pcs.length > 0 && window.__pcs.every((pc) => ['closed', 'failed', 'disconnected'].includes(pc.connectionState) || pc.signalingState === 'closed');
})();
