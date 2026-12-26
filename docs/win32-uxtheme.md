# Native UxTheme window geometry subset

Flow implements a small pinned `uxtheme.dll` system module. Static imports,
named dynamic lookup and module identity all refer to the same original
kernel implementation. No Microsoft DLL, external visual style file, dummy
success return or application-specific launch bypass is used.

Supported calls:

- [OpenThemeDataForDpi](https://learn.microsoft.com/en-us/windows/win32/api/uxtheme/nf-uxtheme-openthemedatafordpi)
  and [OpenThemeData](https://learn.microsoft.com/en-us/windows/win32/api/uxtheme/nf-uxtheme-openthemedata):
  the single native 96-DPI profile and the WINDOW class, selected
  case-insensitively from a bounded, semicolon-delimited UTF-16 list.
  A caller can pass NULL for unattached class data or a valid window owned by
  that process. A successful call allocates one of eight genuine process-local
  theme resources with an opaque generational handle. Invalid HWND, other DPI,
  missing class and exhausted table are explicit NULL failures.
- [CloseThemeData](https://learn.microsoft.com/en-us/windows/win32/api/uxtheme/nf-uxtheme-closethemedata):
  releases a live resource; NULL, wrong or stale handles fail with E_HANDLE.
  Process teardown clears allocated resources, and slot reuse does not revive
  closed handles.
- [HitTestThemeBackground](https://learn.microsoft.com/en-us/windows/win32/api/uxtheme/nf-uxtheme-hittestthemebackground):
  WINDOW / WP_CAPTION part 1, active, inactive and disabled states. Uses Flow's
  rectangular input geometry (not a Windows .msstyles bitmap). The actual
  native desktop resize width, eight pixels, is shared with the implementation.
  Signed POINT coordinates and exclusive right/bottom RECT bounds are honored.
  Background segment, fixed border, caption and individual/system resize
  margin options classify the middle, edges and corners using the documented
  [hit-test codes](https://learn.microsoft.com/en-us/windows/win32/controls/theme-hit-test-retval);
  selected resizing edges take priority over caption; an unselected edge in
  resize mode is HTBORDER. On tiny rectangles the margins fit within the
  dimensions rather than overlap. A NULL HDC is allowed; a non-NULL HDC must
  be a live supported context.

Theme handles hold immutable native class data, not the HWND itself; the app
owns their lifetime and may close them after destroying its window. There
is no arbitrary theme reload mechanism in this profile. Other classes, parts,
DPI values, non-NULL clipping regions, sizing-template flags, and combinations
of fixed-border and caption options are not supported. This subset does not
implement loading or drawing Windows visual styles, arbitrary shaped or alpha
hit tests, multiple monitors, DPI virtualization, or a full Windows GUI.
The complete RECT and output WORD are validated against the caller's process
memory. HRESULT failures do not modify the output; the result is written only
when the real calculation succeeds. Only the two-byte WORD is written.

Build and exercise the real entry points with a generated x64 PE in a fresh,
offline disposable QEMU guest:

```sh
cargo build --locked --release --manifest-path kernel/Cargo.toml
python3 tests/pe_uxtheme_qemu.py --code /path/to/OVMF_CODE_4M.fd \
  --vars /path/to/OVMF_VARS_4M.fd --out /new/theme-evidence
```

The fixture checks static and dynamic identities, module PEB identity,
ordinary and explicit-DPI theme opens, native HWND validation, edge and corner
classification, fixed/caption/resizing options, negative coordinates,
extreme rectangles, pointer and option failures with canaries, table
exhaustion, stale handles and reuse. It must exit 37 with the receipt.

Compatibility audit: the checksum-pinned official RustyFiles 1.3.4 x64
portable release was tested without altering the executable in a separate
offline guest. Its ZIP and inner EXE both matched the pinned hashes in
`tests/rustyfiles_compat.py`. The loader proceeds past the previous missing
UxTheme library and now refuses the unimplemented import
`GetOverlappedResult`. Static imported-name coverage advanced from 357 to 354
unresolved out of 517. The official app does **not** launch; no runtime or
general RustyFiles compatibility is claimed. The official binaries are not
included in this repository, sample images or evidence.
