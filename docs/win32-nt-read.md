# Native synchronous FLOWDATA reads

`NtReadFile` reads bytes from an ordinary FLOWDATA file opened for synchronous reading. A null offset or `FILE_USE_FILE_POINTER_POSITION` uses the current handle position; an explicit offset reads at that position and advances the same cursor on transfer. A read that reaches the end after transferring bytes succeeds with the actual byte count. A nonempty read starting at or beyond the end reports `STATUS_END_OF_FILE` and zero bytes in the native status block. Win32 last error is unchanged.

This path honors existing byte-range locks and validates both output ranges before touching them. It does not grant raw device access or emulate asynchronous native I/O. Event/APC/key arguments, overlapped handles, and non-FLOWDATA files are not supported here. Reads are limited to 64 KiB per call and the first 1 MiB of payload, bounding both the transfer and FAT chain traversal.

`tests/pe_nt_read_qemu.py` checks real disk bytes, the shared Win32/native file position, short and end-of-file reads, and rejected inputs in an offline guest.
