#!/bin/sh
# Records every connection a test run of the program opens, in the network namespace of the
# container test scripts (scripts/lib/egress.sh: only a loopback, no way out), and checks it
# against the names the data sheet allows.
#
#   tools/net-capture.sh SUITE [arguments for the suite]
#     SUITE: matrix | talk | teamserver | call    scripts/<suite>-integration.sh, unchanged
#            corp | telegram | selfhosted         the backend crate's own tests (mock services,
#                                                 fake TDLib, local test servers) in a namespace
#                                                 of their own
#   tools/net-capture.sh --report DIR             the check again, on the files of a run
#
# How: every test binary runs under strace (cargo's runner variable), which follows every
# process the test starts (the sandboxed hosts and media processes too) and writes each
# connect, sendto, sendmsg, sendmmsg and writev with its address and the first bytes (Rust's
# sockets send with send(2) and writev(2); a plain write(2) on a socket is not seen). Nothing
# leaves the namespace, so an attempt to reach another machine fails at once, and strace still
# sees it (a packet capture would not: there is no route). From the bytes the report reads the DNS
# query names, the TLS server name (SNI) of each ClientHello and the Host of each plain HTTP
# request.
#
# The check fails (exit 1) when a run
#   - opens or sends to an address that is not a loopback address,
#   - sends a DNS query, or asks systemd-resolved (through its socket, which the namespace
#     does not cut off) for a name NETCAP_ALLOW does not list,
#   - names a TLS server or HTTP host that NETCAP_ALLOW (space-separated host names and
#     `*.domain` patterns, as DataSheet::lists matches them) does not list.
# Names under .invalid (RFC 2606: they never exist; tests use them for hosts behind a test
# proxy) are always allowed.
# Default NETCAP_ALLOW: localhost 127.0.0.1 ::1 (the containers); for corp also the hosts of
# its data sheet, read from datasheet.rs (the mock services answer for them, so the requests
# still name them).
#
# NETCAP_DIR (default $TMPDIR/whinchat-netcap) keeps one .strace file per test binary; it holds
# the first bytes of each request (test data only), so it stays in the scratch folder.
# Needs podman, python3 and the image docker.io/nicolaka/netshoot (CAPTURE_IMAGE) for strace.
set -eu

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
REPO_DIR=$(cd "$SCRIPT_DIR/.." && pwd)
SELF="$SCRIPT_DIR/net-capture.sh"
CAPTURE_IMAGE=${CAPTURE_IMAGE:-docker.io/nicolaka/netshoot}
NETCAP_DIR=${NETCAP_DIR:-${TMPDIR:-/tmp}/whinchat-netcap}
export NETCAP_DIR

die() { echo "error: $*" >&2; exit 2; }

report() {
  python3 -I - "$1" "${NETCAP_ALLOW:-localhost 127.0.0.1 ::1} *.invalid" <<'PY'
import glob, ipaddress, os, re, sys

d, allow = sys.argv[1], sys.argv[2].lower().split()

def allowed(name):
    name = name.lower().rstrip(".")
    for a in allow:
        if a.startswith("*."):
            if name.endswith(a[1:]) and len(name) > len(a) - 1:
                return True
        elif name == a:
            return True
    return False

def loopback(addr):
    try:
        ip = ipaddress.ip_address(addr)
    except ValueError:
        return False
    if ip.version == 6 and ip.ipv4_mapped:
        ip = ip.ipv4_mapped
    return ip.is_loopback

def unhex(s):
    # strace -xx prints every byte as \xHH; other escapes do not occur then.
    return bytes(int(h, 16) for h in re.findall(r"\\x([0-9a-f]{2})", s))

def sni(b):
    # A TLS record with a ClientHello: walk to the server_name extension.
    try:
        if len(b) < 6 or b[0] != 0x16 or b[5] != 1:
            return None
        p = 9 + 2 + 32
        p += 1 + b[p]
        p += 2 + int.from_bytes(b[p:p + 2], "big")
        p += 1 + b[p]
        end = p + 2 + int.from_bytes(b[p:p + 2], "big")
        p += 2
        while p + 4 <= min(end, len(b)):
            t, n = int.from_bytes(b[p:p + 2], "big"), int.from_bytes(b[p + 2:p + 4], "big")
            if t == 0:
                q = p + 4 + 2 + 1
                ln = int.from_bytes(b[q:q + 2], "big")
                return b[q + 2:q + 2 + ln].decode("ascii", "replace")
            p += 4 + n
        return "(ClientHello cut off)" if end > len(b) else "(no server name)"
    except IndexError:
        return "(ClientHello cut off)"

def http_host(b):
    m = re.match(rb"(GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS|CONNECT) (\S+) HTTP/1\.[01]\r\n", b)
    if not m:
        return None
    h = re.search(rb"\r\n[Hh]ost: *([^\r\n]+)", b)
    return (h.group(1).decode("ascii", "replace") if h else "(no Host)"), m.group(1).decode()

def dns_name(b):
    try:
        p, labels = 12, []
        while b[p]:
            labels.append(b[p + 1:p + 1 + b[p]].decode("ascii", "replace"))
            p += 1 + b[p]
        return ".".join(labels)
    except IndexError:
        return "(cut off)"

ADDR = re.compile(
    r"sa_family=AF_INET, sin_port=htons\((\d+)\), sin_addr=inet_addr\(\"([^\"]+)\"\)"
    r"|sa_family=AF_INET6, sin6_port=htons\((\d+)\).*?inet_pton\(AF_INET6, \"([^\"]+)\""
    r"|sa_family=AF_UNIX, sun_path=(@?\"[^\"]*\")")
SOCK = re.compile(r"^\d+ +(connect|sendto|sendmsg|sendmmsg|writev)\(\d+<(TCP|TCPv6|UDP|UDPv6|UNIX[^:>]*)(?::\[(.*?)\])?>(.*)$")
DATA = re.compile(r"\"((?:\\x[0-9a-f]{2})+)\"")

failed = False
files = sorted(glob.glob(os.path.join(d, "*.strace")))
if not files:
    print("no capture files in " + d)
    sys.exit(1)
for f in files:
    dests, names, unix, bad = {}, {}, set(), []
    for line in open(f, errors="replace"):
        m = SOCK.match(line)
        if not m:
            continue
        call, proto, ends, rest = m.groups()
        a = ADDR.search(rest)
        if proto.startswith("UNIX"):
            if a and a.group(5):
                path = a.group(5)
                unix.add(unhex(path).decode("ascii", "replace") if "\\x" in path else path)
            # glibc's resolver asks systemd-resolved through its socket, which answers
            # from outside the namespace: the names asked count as DNS queries.
            for blob in DATA.findall(rest)[:1]:
                q = re.search(rb'"method":"io\.systemd\.Resolve\.Resolve\w+".*?"name":"([^"]*)"', unhex(blob))
                if q:
                    n = q.group(1).decode("ascii", "replace")
                    names.setdefault(("resolve", n), set()).add("-")
                    if not allowed(n):
                        bad.append("name lookup for %s (systemd-resolved)" % n)
            continue
        host = port = None
        if a and a.group(2):
            host, port = a.group(2), a.group(1)
        elif a and a.group(4):
            host, port = a.group(4), a.group(3)
        elif ends and "->" in ends:
            host, port = ends.split("->")[1].rsplit(":", 1)
        if host is None:
            continue
        if "\\x" in host:
            host = unhex(host).decode("ascii", "replace")
        host = host.strip("[]")
        key = (proto.rstrip("v6").lower(), host, port)
        # Only what this side opens or addresses; a write on a socket a test server
        # accepted names the client's port.
        if a:
            dests[key] = dests.get(key, 0) + 1
        if not loopback(host):
            bad.append("%s to %s:%s (not a loopback address)" % (call, host, port))
        for blob in DATA.findall(rest)[:1]:
            b = unhex(blob)
            if port == "53" and key[0] == "udp":
                n = dns_name(b)
                names.setdefault(("dns", n), set()).add(port)
                bad.append("DNS query for %s" % n)
                continue
            s = sni(b)
            if s:
                names.setdefault(("tls", s), set()).add(port)
                # No name: a connection to an address, which the address check covers.
                if s != "(no server name)" and not allowed(s):
                    bad.append("TLS server name %s not allowed" % s)
                continue
            h = http_host(b)
            if h:
                names.setdefault(("http", h[0]), set()).add(port)
                if not allowed(h[0].rsplit(":", 1)[0].strip("[]")):
                    bad.append("HTTP host %s not allowed" % h[0])
    print("== " + os.path.basename(f))
    for (proto, host, port), n in sorted(dests.items()):
        print("   %-4s %s:%s  %d" % (proto, host, port, n))
    for (kind, n), ports in sorted(names.items()):
        print("   %-4s name %s (port %s)" % (kind, n, ",".join(sorted(ports))))
    for u in sorted(unix):
        print("   unix %s" % u)
    if not dests:
        print("   (no network connection)")
    for b in sorted(set(bad)):
        print("   FAIL " + b)
        failed = True
print("net-capture: " + ("FAILED" if failed else "every connection is allowed"))
sys.exit(1 if failed else 0)
PY
}

# --- the runner: cargo starts every test binary through this ----------------------------------
if [ "${1:-}" = --run ]; then
  shift
  [ "${WHINCHAT_TEST_NETNS:-}" = 1 ] || die "the capture runs only in the namespace of scripts/lib/egress.sh"
  B=$NETCAP_DIR/bin
  name=$(basename "$1" | sed 's/-[0-9a-f]\{16\}$//')-$(date +%s%N)
  exec "$B/ld-musl-x86_64.so.1" --library-path "$B" "$B/strace" -f -qq -yy -xx -s 2048 \
    -e trace=connect,sendto,sendmsg,sendmmsg,writev -e signal=none -o "$NETCAP_DIR/$name.strace" "$@"
fi

if [ "${1:-}" = --report ]; then
  report "${2:?--report DIR}"
  exit $?
fi

SUITE=${1:?usage: tools/net-capture.sh matrix|talk|teamserver|call|corp|telegram|selfhosted [args]}
shift
if [ "$SUITE" = corp ] && [ -z "${NETCAP_ALLOW:-}" ]; then
  # The hosts of corp_sheet(): exact names, and each domain with its subdomains.
  NETCAP_ALLOW="localhost 127.0.0.1 ::1 $(python3 -I - "$REPO_DIR/crates/whinchat-backend-corp/src/datasheet.rs" <<'PY'
import re, sys
s = open(sys.argv[1]).read().split("#[cfg(test)]")[0]
out = set()
for exact, domains in re.findall(r"hosts\(\s*&\[(.*?)\],\s*&\[(.*?)\],?\s*\)", s, re.S):
    out.update(re.findall(r'"([^"]+)"', exact))
    for d in re.findall(r'"([^"]+)"', domains):
        out.update([d, "*." + d])
for v in re.findall(r"vec!\[(.*?)\]", s, re.S):
    out.update(x for x in re.findall(r'"([^"]+)"', v) if "." in x)
print(" ".join(sorted(out)))
PY
)"
  export NETCAP_ALLOW
fi

# --- outside the namespace: strace from the capture image, the runner ----------------------------
if [ -z "${WHINCHAT_TEST_NETNS:-}" ]; then
  command -v podman >/dev/null 2>&1 || die "missing tool: podman"
  command -v python3 >/dev/null 2>&1 || die "missing tool: python3"
  mkdir -p "$NETCAP_DIR/bin"
  if [ ! -x "$NETCAP_DIR/bin/strace" ]; then
    podman image exists "$CAPTURE_IMAGE" || podman pull -q "$CAPTURE_IMAGE" >/dev/null
    # strace is linked against musl: its loader and libraries come along.
    podman run --rm --network none --user 0:0 -v "$NETCAP_DIR/bin:/out" "$CAPTURE_IMAGE" sh -c \
      'cp /usr/bin/strace /lib/ld-musl-x86_64.so.1 $(ldd /usr/bin/strace | awk "/=>/ { print \$3 }") /out/ && chmod -R a+rX /out'
  fi
  find "$NETCAP_DIR" -maxdepth 1 -name '*.strace' -delete
  CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER=$SELF\ --run
  export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER
fi

status=0
case $SUITE in
  matrix | talk | teamserver | call)
    sh "$REPO_DIR/scripts/$SUITE-integration.sh" "$@" || status=$? ;;
  corp | telegram | selfhosted)
    export ISOLATE_PODMAN=1
    . "$REPO_DIR/scripts/lib/isolate.sh"
    . "$REPO_DIR/scripts/lib/egress.sh"
    if egress_outside; then
      (cd "$REPO_DIR" && cargo test -p "whinchat-backend-$SUITE" --locked --no-run -q) || exit 2
      egress_enter "$SELF" "$SUITE" "$@"
    fi
    egress_check whinchat-netcap-none
    cd "$REPO_DIR"
    cargo test -p "whinchat-backend-$SUITE" --locked -- "$@" || status=$?
    # The child run in the namespace reports; the outer one only passes the status on.
    report "$NETCAP_DIR" || status=1
    exit "$status" ;;
  *) die "unknown suite: $SUITE" ;;
esac
report "$NETCAP_DIR" || status=1
exit "$status"
