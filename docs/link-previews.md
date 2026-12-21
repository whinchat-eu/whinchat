# Link previews on click

A link in a message can show a small preview: the page's title, a short text, the site name
and a small picture. This page describes how that works and what it never does.

## What the person sees

* Under a message that contains a link, each of the first three links gets one line with the
  **host** that a click will contact and a **Preview** button. The tooltip says that the program
  then asks that server for the page, and that a picture on another server is asked for as well.
* **Nothing is requested before the click.** There is no "always preview" setting. Scrolling,
  opening a conversation or receiving a message never contacts the link's server.
* A click is the consent for this one link. The result stays until the person closes it (the
  oldest of 64 results is dropped when there are more) and goes with a restart.
* Settings > Privacy has one switch, **Allow link previews on click**. It is on by default, which
  only means that the button is offered. Off: no button and no request.
* Backends that make previews on their own server (the `capLinkPreviews` capability, for example
  Teams) keep doing that; the card is not shown for them. The two are separate.

## What happens on a click

1. **Clean the address.** Known tracking parameters (`utm_*`, `fbclid`, `gclid` and similar, a list in
   the program) are removed before anything is sent. A fragment is dropped.
2. **Check the address.** Only `https` on port 443, a DNS name with a dot (no IP literal, no
   `localhost`, `.local`, `.internal`, `.home.arpa`), no user name or password, at most 2048
   bytes. Anything else is refused without a request.
3. **Fetch the page in the interface process**, through the same code as the plugin provider
   (`whinchat-plugin-net`, "open mode"):
   * the name is resolved by the program and **every** address is checked (private, loopback,
     link-local, unique-local, CGNAT, multicast, reserved ranges and their IPv4-mapped, 6to4 and
     NAT64 forms); one blocked address refuses the request; the connection is **pinned** to the
     checked addresses, so DNS rebinding cannot change the target. When a proxy applies
     (Settings, Network, or the environment) the proxy resolves instead: the name is checked
     in front on every hop (no address in any spelling, no internal name, https on 443), and a
     failing proxy or a broken proxy setting ends the request with the reason "proxy"; there is
     no direct fallback (`docs/enterprise.md`, "Proxy and SSRF");
   * redirects are followed (at most 3) to **any public https host**, and every hop runs the same
     checks again; the hop's host is a line of the connection log;
   * no cookies, no credentials, no `Referer`, no `Accept-Language`; a generic `User-Agent`
     without a version; no compression;
   * limits: 16 KiB of headers, 10 s in all, **256 KiB** of the page (more is cut, the head of a page
     is enough), 2 MiB for a picture (more is refused), content type must be HTML or an image;
   * two requests at the same time at most; a rate limit protects the other servers.
4. **Parse in the decoder process.** The page bytes (and later the picture bytes) go to
   `whinchat-decoder`, which has no network and no files and runs under Landlock and seccomp
   (`docs/sandbox.md`). It reads the head of the page with a tokenizer (Open Graph, Twitter card,
   `<title>`, `description`), and decodes the picture to at most 240 pixels with the same caps as
   other images. The interface process parses none of it.
   The decoder gets the final address of the page as the base to resolve a relative
   `og:image`; only an `https` picture on a public name is asked for.
5. **Clean the result.** Every string is cut (title 200, text 500, site 100 characters), control
   and direction characters are removed, and the result is shown as plain text, never as markup. The picture is a PNG of
   at most 300 KiB.

The decoder is called twice: the first call parses the page and names the picture, the interface
fetches the picture (a second request, shown in the connection log), the second call decodes it. A
decoder that lies (a picture address that is not allowed, a result that is too large) is
rejected by the interface.

## What is logged and listed

* The **connection log** (Settings > Connections) gets one line per request: time, host,
  `link-previews`, bytes. Never the path or the query.
* The **data sheet** (Settings > Privacy and security > Privacy > data sheet of the program) lists the feature
  `link-previews`: hosts "the server of a link you clicked", categories messages, optional,
  with the same switch.
* The switch is stored in `link-previews.json` beside `gui.json`, not in the settings that are
  exported (the export never switches a network feature on). "Delete all local data" removes it.

## Errors

A failed preview says why in one line and offers a retry: could not fetch, blocked address,
address not allowed, blocked by the proxy setting or the policy, too many previews, the page reader is not available, nothing to show.
The reasons never contain the page.

## Tests

`whinchat-plugin-net` (open mode: redirects, rebinding, mixed answers, truncation, type and size
checks), `whinchat-decoder` (parser unit tests and hostile pages through the sandboxed
process), the service (`core/linkpreview/tests.rs`: nothing before the click, cleaned address,
switch, limits, wipe, one log line per request, a lying decoder) and the QML tests
(`qml/tests/tst_link_preview.qml`). The fuzz target `preview_page` covers the page parser, the
picture path and the address rules (`docs/fuzzing.md`).
