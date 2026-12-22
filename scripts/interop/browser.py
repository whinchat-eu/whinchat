#!/usr/bin/env python3
"""Drives a web client (Element Web or the Talk web UI) in a headless Chromium for the interop
tests (scripts/interop-integration.sh). Runs inside the browser container.

    browser.py element|talk

The browser signs in as alice, waits for the test (the Whinchat side, bob) to name the room
(file `room` in the work folder), opens it and starts a video call. Then it answers the test's
requests: `measure-<name>` -> `result-<name>.json` (window.__measure of shim.js), and when the
call is over it writes `ended.json`. Then the second call, in the same session (a second
sign-in of Element would have to confirm the new session first): the browser says `2-ready` and
takes the video call that the test places; its files carry `2-`. Anything that goes wrong lands
in `error` (and a screenshot `error.png`), which the test reports.

Media are synthetic only: Chromium's fake camera (a moving test pattern) and a generated 440 Hz
tone as the fake microphone. No real device is opened. The host resolver maps every name except
localhost to nothing, so the browser cannot reach any other service.
"""

import json
import math
import os
import struct
import sys
import time
import traceback
import urllib.parse
import wave

from selenium import webdriver
from selenium.webdriver.chrome.service import Service
from selenium.webdriver.common.by import By
from selenium.webdriver.common.keys import Keys

WORK = os.environ.get("INTEROP_WORK", "/work")
# The files of the second call carry "2-" (both calls run in one browser session).
ROUND = [""]
HERE = os.path.dirname(os.path.abspath(__file__))


def log(*a):
    print("[browser]", time.strftime("%H:%M:%S"), *a, flush=True)


def put(name, value):
    name = ROUND[0] + name
    tmp = os.path.join(WORK, "." + name + ".tmp")
    with open(tmp, "w") as f:
        f.write(value if isinstance(value, str) else json.dumps(value))
    os.replace(tmp, os.path.join(WORK, name))


def gave_up():
    """The test failed on its side and wants this side's report."""
    if os.path.exists(os.path.join(WORK, "abort")):
        raise RuntimeError("the test gave up")


def wait_file(name, secs):
    path = os.path.join(WORK, ROUND[0] + name)
    end = time.time() + secs
    while time.time() < end:
        gave_up()
        if os.path.exists(path):
            with open(path) as f:
                return f.read().strip()
        time.sleep(0.2)
    raise TimeoutError("no " + name + " from the test")


def env_file(path):
    vals = {}
    with open(path) as f:
        for line in f:
            if "=" in line and not line.startswith("#"):
                k, v = line.rstrip("\n").split("=", 1)
                vals[k] = v
    return vals


def tone_wav(path, secs=10, rate=48000):
    """A 440 Hz sine at about -10 dBFS, the same as Whinchat's synthetic microphone."""
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        amp = 10000
        w.writeframes(b"".join(
            struct.pack("<h", int(amp * math.sin(2 * math.pi * 440 * i / rate))) for i in range(secs * rate)))


def browser():
    wav = os.path.join(WORK, "tone.wav")
    tone_wav(wav)
    o = webdriver.ChromeOptions()
    o.binary_location = "/usr/bin/chromium"
    for a in [
        "--headless=new",
        # The container is the sandbox; Chromium's own needs user namespaces it does not get here.
        "--no-sandbox",
        "--disable-dev-shm-usage",
        "--window-size=1400,1000",
        "--use-fake-device-for-media-stream",
        "--use-fake-ui-for-media-stream",
        "--use-file-for-fake-audio-capture=" + wav,
        # The TURN server is reached on the loopback (a forwarded port), so the loopback must be
        # one of the networks WebRTC uses; the relay policy of shim.js keeps it off the candidates.
        "--allow-loopback-in-peer-connection",
        # No sound device in the container: a fake output pulls the received audio in real time.
        "--disable-audio-output",
        "--disable-features=WebRtcHideLocalIpsWithMdns",
        "--autoplay-policy=no-user-gesture-required",
        "--host-resolver-rules=MAP localhost 127.0.0.1, MAP * ~NOTFOUND",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-sync",
        "--disable-default-apps",
        "--disable-domain-reliability",
        "--disable-breakpad",
        "--no-pings",
        "--no-first-run",
        "--user-data-dir=/tmp/profile",
        # Talk warns about "HeadlessChrome" as an unsupported browser.
        "--user-agent=Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) "
        "Chrome/156.0.0.0 Safari/537.36",
    ]:
        o.add_argument(a)
    # "performance": the network log of the page, for outside_requests.
    o.set_capability("goog:loggingPrefs", {"browser": "ALL", "performance": "ALL"})
    d = webdriver.Chrome(service=Service("/usr/bin/chromedriver"), options=o)
    with open(os.path.join(HERE, "shim.js")) as f:
        d.execute_cdp_cmd("Page.addScriptToEvaluateOnNewDocument", {"source": f.read()})
    return d


def find(d, css, secs=60):
    end = time.time() + secs
    while time.time() < end:
        for e in d.find_elements(By.CSS_SELECTOR, css):
            try:
                if e.is_displayed():
                    return e
            except Exception:  # replaced by the page meanwhile
                pass
        time.sleep(0.3)
    raise TimeoutError("no element " + css)


CLICK_TEXT = """
const [texts, tags] = arguments;
// A button of an open dialog first: the page behind it may have one of the same name.
for (const sel of tags.map((t) => `[role=dialog] ${t}`).concat(tags)) {
  for (const e of document.querySelectorAll(sel)) {
    const t = (e.innerText || '').trim();
    if (e.offsetParent && texts.includes(t)) {
      // Later, so that a handler that takes long does not hold up the driver.
      setTimeout(() => e.click(), 0);
      return t;
    }
  }
}
return null;
"""


def click_text(d, texts, secs=0.0, tags=("button", "div[role=button]", "a")):
    """Clicks the first visible element whose text is one of `texts`; True if it found one."""
    end = time.time() + secs
    while True:
        t = d.execute_script(CLICK_TEXT, list(texts), list(tags))
        if t is not None:
            log("clicked", repr(t))
            return True
        if time.time() >= end:
            return False
        gave_up()
        time.sleep(0.3)


NAMED = """
const names = arguments[0];
const label = (b) => {
  const ids = (b.getAttribute('aria-labelledby') || '').split(' ').filter(Boolean);
  const by = ids.map((i) => document.getElementById(i)).filter(Boolean).map((e) => e.textContent.trim()).join(' ');
  return b.getAttribute('aria-label') || by || b.getAttribute('title') || '';
};
for (const b of document.querySelectorAll('button, [role=button]')) {
  if (b.offsetParent && names.includes(label(b))) return b;
}
// Tooltips that name a button exist only while it has the focus.
for (const b of document.querySelectorAll('button[aria-labelledby], [role=button][aria-labelledby]')) {
  if (!b.offsetParent || label(b)) continue;
  b.focus();
  if (names.includes(label(b))) return b;
}
return null;
"""


def find_named(d, names, secs):
    """The visible button whose accessible name is one of `names`."""
    end = time.time() + secs
    while time.time() < end:
        b = d.execute_script(NAMED, list(names))
        if b:
            return b
        time.sleep(0.5)
    raise TimeoutError("no button " + " / ".join(names))


def until(d, script, secs, what):
    end = time.time() + secs
    while time.time() < end:
        gave_up()
        if d.execute_async_script("const cb = arguments[arguments.length - 1];"
                                  "Promise.resolve((" + script + ")()).then(cb, () => cb(false));"):
            return
        time.sleep(0.5)
    raise TimeoutError(what)


def outside_requests(d):
    """Hosts beyond this machine that the page asked for since the last call (Chromium's network
    log). The network namespace lets nothing out; this shows that the web client did not try."""
    hosts, seen = set(), 0
    for entry in d.get_log("performance"):
        m = json.loads(entry["message"])["message"]
        if m.get("method") not in ("Network.requestWillBeSent", "Network.webSocketCreated"):
            continue
        url = m["params"].get("request", {}).get("url") or m["params"].get("url", "")
        seen += 1
        host = urllib.parse.urlsplit(url).hostname
        if url.split(":", 1)[0] in ("http", "https", "ws", "wss") and host not in ("localhost", "127.0.0.1"):
            hosts.add(host)
    log("network log:", seen, "requests, outside this machine:", sorted(hosts) or "none")
    # A page that polls its server asks for something in every call: an empty log is a broken one.
    if not seen:
        raise RuntimeError("Chromium's network log is empty")
    return sorted(hosts)


def serve(d, hangup):
    """Answers measure requests until the call is over; `hangup` ends it from this side."""
    put("remote.sdp", d.execute_script(
        "return window.__pcs.map((p) => p.remoteDescription && p.remoteDescription.sdp).join('\\n----\\n')"))
    put("connected", "1")
    log("call is up")
    done = set()
    while True:
        for f in sorted(os.listdir(WORK)):
            if not f.startswith(ROUND[0]) or (not ROUND[0] and f.startswith("2-")):
                continue
            n = f[len(ROUND[0]):]
            if n.startswith("measure-") and n not in done:
                done.add(n)
                secs = float(open(os.path.join(WORK, f)).read().strip() or "4")
                r = d.execute_async_script(
                    "const cb = arguments[arguments.length - 1];"
                    "window.__measure(arguments[0]).then(cb, (e) => cb({error: String(e)}));", secs)
                log(n, json.dumps(r))
                put("result-" + n[len("measure-"):] + ".json", r)
            if n == "hangup" and "hangup" not in done:
                done.add("hangup")
                hangup()
        if d.execute_script("return window.__over()"):
            break
        gave_up()
        time.sleep(0.2)
    time.sleep(1)
    outside = outside_requests(d)
    if outside:
        raise RuntimeError("the web client asked for hosts beyond this machine: " + ", ".join(outside))
    put("ended.json", {"over": True})
    d.save_screenshot(os.path.join(WORK, "ended.png"))
    log("call is over")


def element(d):
    e = env_file("/env/matrix.env")
    url = os.environ["INTEROP_ELEMENT_URL"]
    d.get(url + "/#/login")
    find(d, "#mx_LoginForm_username", 120).send_keys(e["WHINCHAT_MATRIX_ALICE_USER"])
    pw = find(d, "#mx_LoginForm_password")
    pw.send_keys(e["WHINCHAT_MATRIX_ALICE_PASSWORD"])
    pw.send_keys(Keys.ENTER)
    find(d, ".mx_RoomList, .mx_LeftPanel", 120)
    log("signed in")
    room = wait_file("room", 300)
    d.get(url + "/#/room/" + room)
    # The prompts of a new session that stand in the way (none of them changes the call).
    click_text(d, {"Dismiss", "Later", "Not now", "OK", "Continue"}, 3)
    btn = find_named(d, ["Video call"], 120)
    d.save_screenshot(os.path.join(WORK, "room.png"))

    def hangup():
        d.execute_script("arguments[0].click()", find_named(d, ["Hangup", "End call"], 10))

    # First the browser calls, then Whinchat calls the browser.
    d.execute_script("arguments[0].click()", btn)
    log("video call placed")
    until(d, "window.__connected", 150, "the call did not come up")
    d.save_screenshot(os.path.join(WORK, "call.png"))
    serve(d, hangup)
    ROUND[0] = "2-"
    find_named(d, ["Video call"], 60)
    put("ready", "1")
    if not click_text(d, {"Accept"}, 150):
        raise TimeoutError("no incoming call")
    log("call accepted")
    until(d, "window.__connected", 150, "the call did not come up")
    d.save_screenshot(os.path.join(WORK, "2-call.png"))
    serve(d, hangup)


IN_CALL = """
return [...document.querySelectorAll('button, [role=button]')].some((b) => b.offsetParent
  && [b.getAttribute('aria-label'), (b.textContent || '').trim()].includes('Leave call'));
"""


def talk(d):
    e = env_file("/env/talk.env")
    url = e["WHINCHAT_TALK_URL"]
    # After the test's own sign-in: Nextcloud on SQLite may answer a login that comes at the
    # same time with an error.
    room = wait_file("room", 300)
    for _ in range(3):
        d.get(url + "/login")
        find(d, "#user", 120).send_keys(e["WHINCHAT_TALK_ALICE_USER"])
        pw = find(d, "#password")
        pw.send_keys(e["WHINCHAT_TALK_ALICE_PASSWORD"])
        pw.send_keys(Keys.ENTER)
        # The login page has a header too: signed in is when the browser left it.
        end = time.time() + 120
        while "/login" in d.current_url and "Internal Server Error" not in d.page_source:
            if time.time() > end:
                raise TimeoutError("the sign-in did not finish")
            time.sleep(0.3)
        if "/login" not in d.current_url:
            break
        log("the server failed the sign-in; again")
        time.sleep(2)
    else:
        raise RuntimeError("the sign-in failed three times")
    log("signed in")
    d.get(url + "/index.php/call/" + room)

    def join(texts, what, secs):
        if not click_text(d, texts, secs):
            raise TimeoutError(what)
        # The device check before a call (if shown) has its own button of the same name. On a
        # loaded machine the page takes a click before it has joined the room, or the check
        # opens late: the check's button, else the page's, is clicked until the call view shows.
        time.sleep(2)
        d.save_screenshot(os.path.join(WORK, ROUND[0] + "room.png"))
        end = time.time() + 60
        while not d.execute_script(IN_CALL) and time.time() < end:
            if not click_text(d, texts, 0, tags=("[role=dialog] button",)):
                click_text(d, texts, 0)
            time.sleep(3)
            gave_up()
        until(d, "window.__connected", 150, "the call did not come up")
        d.save_screenshot(os.path.join(WORK, ROUND[0] + "call.png"))

    def hangup():
        click_text(d, {"Leave call", "End call for everyone"}, 10)

    # First the browser calls, then Whinchat calls the browser.
    join({"Start call", "Join call"}, "no call button", 120)
    log("call started")
    serve(d, hangup)
    ROUND[0] = "2-"
    # A fresh page: the old call's view is gone.
    d.get(url + "/index.php/call/" + room)
    find(d, "#app-content, main", 120)
    time.sleep(3)
    put("ready", "1")
    join({"Join call"}, "no call to join", 150)
    log("call joined")
    serve(d, hangup)


def main():
    what = sys.argv[1]
    d = browser()
    try:
        {"element": element, "talk": talk}[what](d)
    except Exception as ex:
        log("failed:", ex)
        try:
            d.save_screenshot(os.path.join(WORK, "error.png"))
            log("connections:\n" + d.execute_async_script(
                "const cb = arguments[arguments.length - 1]; window.__diag().then(cb, (e) => cb(String(e)));"))
            log("buttons:", d.execute_script(
                "return [...document.querySelectorAll('button, [role=button]')].filter(b => b.offsetParent)"
                ".map(b => (b.getAttribute('aria-label') || b.textContent.trim() || b.outerHTML).slice(0, 160)).join(' | ')"))
            with open(os.path.join(WORK, "console.log"), "w") as f:
                for entry in d.get_log("browser"):
                    f.write(f'{entry.get("level")} {entry.get("message", "")[:600]}\n')
        except Exception:
            pass
        put("error", what + ": " + "".join(traceback.format_exception_only(type(ex), ex)).strip())
        sys.exit(1)
    finally:
        d.quit()


if __name__ == "__main__":
    main()
