#!/bin/sh
# Calls between Whinchat and real web clients, all on this machine: Element Web (its one-to-one
# calls, m.call.*) against a local Synapse with a local coturn, and the Talk web UI of a local
# Nextcloud (internal signalling). Each web client runs in a headless Chromium in a container
# (Debian's Chromium, image built from scripts/interop/Containerfile) with synthetic media only:
# Chromium's fake camera and a generated 440 Hz tone as its microphone. The Whinchat side is one
# core of the end-to-end call tests with its synthetic devices.
#   sh scripts/interop-integration.sh [extra test arguments, e.g. --nocapture]
#   CALL_TALK= sh scripts/interop-integration.sh   (Element only, without Nextcloud)
#   CALL_FILTER=interop::element sh scripts/interop-integration.sh   (one test)
# Same isolation and clean-up as scripts/call-integration.sh, which does the work (CALL_INTEROP):
# scratch profile folders, 127.0.0.1 only, random ports, test CAs trusted only inside the browser
# container. Needs podman, curl, jq, openssl; the images docker.io/coturn/coturn,
# docker.io/matrixdotorg/synapse, docker.io/vectorim/element-web, docker.io/library/nextcloud and
# docker.io/library/debian (the Talk app comes from the Nextcloud app store, the browser from
# Debian's packages). Not part of the blocking CI. See docs/calls.md, "Interop with web clients".
set -eu
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
export CALL_INTEROP=1
export CALL_TALK="${CALL_TALK-1}"
# Without Nextcloud only the Element test runs.
if [ -n "$CALL_TALK" ]; then
    export CALL_FILTER="${CALL_FILTER:-e2e_calls::interop}"
else
    export CALL_FILTER="${CALL_FILTER:-e2e_calls::interop::element}"
fi
export CALL_PREFIX="${CALL_PREFIX:-whinchat-interop-test}"
exec sh "$SCRIPT_DIR/call-integration.sh" "$@"
