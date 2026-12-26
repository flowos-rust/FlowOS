# LZNT1 buffer decompression for Windows apps

`RtlDecompressBufferEx` implements `COMPRESSION_FORMAT_LZNT1` for input and output buffers up to 64 KiB each. It expands stored and compressed chunks, including overlapping matches, and returns the true byte count. Buffers are checked before use. Expansion stays in private scratch memory until the entire stream succeeds, so truncated headers or tokens, invalid offsets, and too-short output buffers do not publish partial data. Win32 last error is unchanged.

This slice does not implement LZNT1 compression, other compression formats, fragment reads, or a compression workspace-size query. It checks the caller's 4 KiB decompression workspace as required by the API but does not use its contents. Chunks follow the format in Microsoft MS-XCA section 2.5. The host unit tests include the published example from section 3.3; `tests/pe_lznt1_qemu.py` checks the native API in a ring-3 guest.
