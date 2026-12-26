# Win32 fixed local memory

`LocalAlloc` supports fixed blocks, with optional `LMEM_ZEROINIT`. The return value is a real address in the calling PE's heap arena. A fixed zero-size request reserves one allocation unit; other requests reserve the required number of 256-byte units. `GlobalMemoryStatusEx` accounts for the resulting change in available heap space. Each PE can own up to 64 local allocations, subject to its actual heap capacity.

`LocalFree` only releases the exact address of a currently owned local block. It returns null on success or when passed null; on failure it returns the original address. A local block has its own allocation record, so the Heap and Global APIs cannot free it, and `LocalFree` cannot free their blocks. As with other fixed pointers, a freed address can be reused by a later allocation and is not a lifetime token.

Movable blocks and flags other than zero-initialization are refused. `tests/pe_local_memory_qemu.py` checks byte-level zeroing after reuse, real accounting, exact-base requirements, invalid and repeated frees, allocator boundaries, and unsupported and oversized requests.

Microsoft references: [LocalAlloc](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-localalloc) and [LocalFree](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-localfree).
