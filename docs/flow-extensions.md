# Flow extensions (.FEX)

A Flow extension is one small local text file in `FLOWEXT/` on
FLOWDATA. It is declarative rules, never code: no script, network,
file, cookie or allocation is reachable from it. The kernel
(`kernel/src/browser.rs`) parses it whole at boot and applies the
rules in place to page text the browser already fetched.

This is not a Chrome/WebExtension format and there is no store.
Chrome extensions need a JavaScript engine, DOM, CSS, HTTPS and the
WebExtension APIs; Flow has none of those yet.

## Format

One `key: value` per line, `#` comments, printable ASCII:

```
flow-extension: 1
name: Quiet Web
version: 1
description: Hides ad lines and ad links.
permission: page-text
hide-line: ADVERTISEMENT
hide-link: /ads/
```

Required: `flow-extension: 1`, `name:` (up to 32 bytes),
`permission: page-text` (the only permission that exists), and at
least one rule. Optional: `version:`, `description:` (64 bytes),
and `host:` (one plain host name up to 48 bytes): with it the
extension applies only to that host and its subdomains (an IP
address matches exactly); without it, every site, as before.

Rules (1 to 8, patterns 2 to 48 bytes, case-insensitive):
`hide-line:` removes a whole rendered text line containing the
pattern; `hide-link:` drops a link whose URL contains the pattern.
Surviving link ranges are remapped exactly.

## Limits and memory

At most 4 extensions, 1024 bytes per file, 8 rules each. An unknown
key, another permission, a duplicate, a control byte or an oversized
file refuses the whole file by name in the Extensions panel; nothing
half-applies. Enabled/disabled state is saved in `FLOWEXT/STATE.TXT`
(disabled file names only; no history is stored).

Measured from `size_of_val` on the browser's own named buffers, shown
live in the panel as the RAM receipt: 170,816 B reserved + 52,148 B
transient while fetching (that transient includes the HTTP gzip
decoder's fixed 32,768 B output and 1,092 B Huffman workspace;
reserved is the whole browser state: four fixed tabs at 40,880 B a
tab -- page text, links, history, form and all -- plus the shared
12-cookie session jar),
extension slots 3,360 B total (728 B per slot). Shared system memory (framebuffer, network driver, stacks,
kernel code) is not included or claimed. An extension allocates
nothing per page, so it cannot grow past its fixed slot.

The browser itself decodes one bounded, CRC-checked HTTP
`Content-Encoding: gzip` layer (single member, chunked allowed,
16,384 B on the wire and 32,768 B decoded; damaged or oversized
replies are refused whole). HTTP `deflate`, Brotli, stacked or
multi-member gzip are still refused, and Files' ZIP reader is
still stored-only -- the gzip decoder does not make ZIP DEFLATE
work. Pages are UTF-8 Arabic and Latin text, with one GET search form
and memory-only session cookies; still no HTTPS/TLS, JavaScript,
CSS, images, POST or password forms, and tabs are not restored
across a reboot. A hide-line pattern may be
valid Arabic UTF-8; every other field stays printable ASCII.
